//! Estimate tokens and check the budget for the final main output.

use std::num::NonZeroU64;
use std::path::Path;

use super::config::ProjectConfig;
use super::TokenBudget;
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

    #[must_use = "a budget breach must prevent the output write"]
    pub(super) fn check_tokens(
        &self,
        output: Option<&WriteTarget>,
        content: &str,
    ) -> Result<(), TokenBudget> {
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
