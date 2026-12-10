use super::entity::EntitySnapshot;

#[derive(Debug, Clone)]
pub struct UndoAction {
    pub added: Vec<EntitySnapshot>,
    pub removed: Vec<EntitySnapshot>,
    pub modified: Vec<(String, EntitySnapshot, EntitySnapshot)>, // (uid, before, after)
}

impl UndoAction {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.modified.is_empty()
    }
}

pub struct UndoStack {
    pub undo_stack: Vec<UndoAction>,
    pub redo_stack: Vec<UndoAction>,
    pub max_history: usize,
}

impl UndoStack {
    pub fn new(max_history: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_history,
        }
    }

    pub fn push(&mut self, action: UndoAction) {
        if !action.is_empty() {
            self.undo_stack.push(action);
            self.redo_stack.clear();
            if self.undo_stack.len() > self.max_history {
                self.undo_stack.remove(0);
            }
        }
    }

    pub fn merge_last_modification(
        &mut self,
        after_states: &std::collections::HashMap<String, EntitySnapshot>,
    ) -> bool {
        if self.undo_stack.is_empty() {
            return false;
        }
        let last_entry = self.undo_stack.last_mut().unwrap();
        if !last_entry.added.is_empty() || !last_entry.removed.is_empty() {
            return false;
        }
        if last_entry.modified.is_empty() {
            return false;
        }

        let last_uids: std::collections::HashSet<String> =
            last_entry.modified.iter().map(|t| t.0.clone()).collect();
        let current_uids: std::collections::HashSet<String> =
            after_states.keys().cloned().collect();

        if last_uids != current_uids {
            return false;
        }

        let mut new_modified = Vec::new();
        for (uid, state_before, _) in &last_entry.modified {
            if let Some(state_after) = after_states.get(uid) {
                new_modified.push((uid.clone(), state_before.clone(), state_after.clone()));
            }
        }

        last_entry.modified = new_modified;
        true
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}