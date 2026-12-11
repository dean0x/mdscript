//! The static walk's input record. It survives a refusal of the walk.

use indexmap::IndexSet;

use super::{MdsError, MemBudget, Part};

pub(super) enum ReadClass {
    Module,
    Page,
    Index,
    AbsentProbe,
}

#[derive(Default)]
pub(super) struct PageReadSet {
    pub(super) modules: IndexSet<String>,
    pub(super) pages: IndexSet<String>,
    pub(super) indexes: IndexSet<String>,
    pub(super) absent_probes: IndexSet<String>,
    /// The last lookup or read that did not complete. The walk stops at that fault.
    pub(super) failed_attempt: Option<String>,
}

impl PageReadSet {
    pub(super) fn start(&mut self, key: &str, mem: &mut MemBudget) -> Result<(), MdsError> {
        if self.failed_attempt.as_deref() != Some(key) {
            // Include the slot that will keep this key if the read completes.
            mem.charge(
                Part::Buffers,
                key.len().checked_add(2 * size_of::<String>()),
            )?;
            self.failed_attempt = Some(key.to_owned());
        }
        Ok(())
    }

    pub(super) fn complete(&mut self, class: ReadClass) -> Result<(), MdsError> {
        let key = self.failed_attempt.take().ok_or_else(MdsError::internal)?;
        let keys = match class {
            ReadClass::Module => &mut self.modules,
            ReadClass::Page => &mut self.pages,
            ReadClass::Index => &mut self.indexes,
            ReadClass::AbsentProbe => &mut self.absent_probes,
        };
        keys.insert(key);
        Ok(())
    }
}
