//! Estimate tokens and check the budget for the final main output.

use std::num::NonZeroU64;
use std::path::Path;

use super::config::ProjectConfig;
use super::source_map::{apply_source_map_file_label, embed_map_in_content};
use super::{CompileOutput, TokenBudget};
use crate::output::{safe_inline, safe_path, WriteTarget};

enum Estimator {
    BytesQuarter,
}

impl Estimator {
    fn estimate(self, content: &str) -> u64 {
        match self {
            Self::BytesQuarter => (content.len() as u64).div_ceil(4),
        }
    }
}

/// Warn after a successful watch write. Quiet mode suppresses this warning, as it does
/// other compile warnings.
pub(crate) fn warn_over_budget(
    budget: Option<NonZeroU64>,
    output: Option<&WriteTarget>,
    content: &str,
    quiet: bool,
) {
    let Some(budget) = budget.filter(|_| !quiet) else {
        return;
    };
    let estimate = Estimator::BytesQuarter.estimate(content);
    if estimate > budget.get() {
        let path = output.map_or(Path::new("stdout"), |target| target.shown.as_path());
        crate::output::ewriteln!(
            "warning: {}: token estimate of {} exceeds the budget of {}",
            safe_path(path),
            safe_inline(estimate),
            safe_inline(budget)
        );
    }
}

pub(super) struct CheckedOutput {
    pub(super) compiled: CompileOutput,
    pub(super) budget: miette::Result<()>,
}

pub(super) struct TokenCheck {
    report: bool,
    budget: Option<NonZeroU64>,
}

impl TokenCheck {
    pub(super) fn for_build(report: bool, config: Option<&ProjectConfig>) -> Self {
        Self {
            report,
            budget: config.and_then(|config| config.config.build.token_budget),
        }
    }

    /// Count the bytes that the writer will use, after it sets the map label and embeds any inline map.
    pub(super) fn check_main_output(
        &self,
        mut compiled: CompileOutput,
        output: Option<&WriteTarget>,
        stdin: bool,
        inline: bool,
    ) -> CheckedOutput {
        if let Some(map) = &mut compiled.source_map {
            apply_source_map_file_label(map, output.map(|target| target.path.as_path()), stdin);
        }
        if inline {
            compiled.content = embed_map_in_content(compiled.content, compiled.source_map.as_ref());
        }
        let budget = self
            .check_tokens(output, &compiled.content)
            .map_err(Into::into);
        CheckedOutput { compiled, budget }
    }

    #[must_use = "a budget breach must prevent the output write"]
    fn check_tokens(&self, output: Option<&WriteTarget>, content: &str) -> Result<(), TokenBudget> {
        let estimate = Estimator::BytesQuarter.estimate(content);
        let breach = self.budget.filter(|budget| estimate > budget.get());
        if !self.report && breach.is_none() {
            return Ok(());
        }
        let path = output.map_or(Path::new("stdout"), |target| target.shown.as_path());
        if self.report {
            crate::output::ewriteln!(
                "Tokens: {} ~{} (approximate: UTF-8 bytes / 4)",
                safe_path(path),
                safe_inline(estimate)
            );
        }
        if let Some(budget) = breach {
            return Err(TokenBudget {
                label: safe_path(path),
                estimate,
                budget,
            });
        }
        Ok(())
    }
}
