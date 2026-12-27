//! Two sessions side by side.

use crate::dialogs::Id;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Split {
    pub left: Id,
    pub right: Id,
    /// How much of the width the left one has.
    pub ratio: f32,
}

impl Split {
    pub fn has(&self, id: Id) -> bool {
        self.left == id || self.right == id
    }

    pub fn other(&self, id: Id) -> Id {
        if self.left == id { self.right } else { self.left }
    }

    /// Shows a session in place of another.
    pub fn replace(&mut self, old: Id, new: Id) {
        if self.left == old {
            self.left = new;
        } else {
            self.right = new;
        }
    }
}
