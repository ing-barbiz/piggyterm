//! The window split in sections, each one with its own tabs.

use eframe::egui::{Rect, vec2};

use crate::dialogs::Id;

/// Between two sections.
const GAP: f32 = 6.0;

/// Where a tab is dropped on a section.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// Among its tabs, before the one at this position.
    Tab(usize),
    Left,
    Right,
    Above,
    Below,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub id: u64,
    /// A session is in one section only. Only the first section can be empty, when nothing is open.
    pub tabs: Vec<Id>,
    pub shown: Option<Id>,
    /// The tab that the next session opened with a single click replaces.
    pub preview: Option<Id>,
}

impl Section {
    fn remove(&mut self, tab: Id) {
        let Some(place) = self.tabs.iter().position(|t| *t == tab) else { return };
        self.tabs.remove(place);
        self.preview = self.preview.filter(|p| *p != tab);
        if self.shown == Some(tab) {
            self.shown = self.tabs.get(place).or(self.tabs.last()).copied();
        }
    }
}

enum Node {
    Section(Section),
    Split {
        id: u64,
        /// Side by side, or one above the other.
        beside: bool,
        /// How much of the space the first one has.
        ratio: f32,
        parts: Box<[Node; 2]>,
    },
}

/// The bar between two sections, which can be dragged.
pub struct Handle {
    pub split: u64,
    pub beside: bool,
    pub rect: Rect,
    /// Of the two sections together.
    pub area: Rect,
}

pub struct Layout {
    root: Node,
    /// The section that has the keyboard.
    front: u64,
    next_id: u64,
}

impl Default for Layout {
    fn default() -> Self {
        Self { root: Node::Section(Section::default()), front: 0, next_id: 0 }
    }
}

impl Node {
    fn sections<'a>(&'a self, found: &mut Vec<&'a Section>) {
        match self {
            Self::Section(section) => found.push(section),
            Self::Split { parts, .. } => parts.iter().for_each(|part| part.sections(found)),
        }
    }

    fn find(&mut self, wanted: &impl Fn(&Section) -> bool) -> Option<&mut Section> {
        match self {
            Self::Section(section) => wanted(section).then_some(section),
            Self::Split { parts, .. } => parts.iter_mut().find_map(|part| part.find(wanted)),
        }
    }

    /// Without the empty sections. `None` when there is nothing left.
    fn pruned(self) -> Option<Self> {
        match self {
            Self::Section(section) => (!section.tabs.is_empty()).then_some(Self::Section(section)),
            Self::Split { id, beside, ratio, parts } => {
                let [first, second] = *parts;
                match (first.pruned(), second.pruned()) {
                    (Some(a), Some(b)) => Some(Self::Split { id, beside, ratio, parts: Box::new([a, b]) }),
                    (one, other) => one.or(other),
                }
            }
        }
    }

    fn split(&mut self, target: u64, id: u64, new: Section, place: Place) {
        match self {
            Self::Section(section) if section.id == target => {
                let old = Self::Section(std::mem::take(section));
                let new = Self::Section(new);
                let beside = matches!(place, Place::Left | Place::Right);
                let parts = if matches!(place, Place::Left | Place::Above) { [new, old] } else { [old, new] };
                *self = Self::Split { id, beside, ratio: 0.5, parts: Box::new(parts) };
            }
            Self::Section(_) => {}
            Self::Split { parts, .. } => {
                // The one that has it, as the new section must not be split again.
                let has = |part: &Self| {
                    let mut sections = Vec::new();
                    part.sections(&mut sections);
                    sections.iter().any(|s| s.id == target)
                };
                if let Some(part) = parts.iter_mut().find(|part| has(part)) {
                    part.split(target, id, new, place);
                }
            }
        }
    }

    fn arrange(&self, area: Rect, sections: &mut Vec<(u64, Rect)>, handles: &mut Vec<Handle>) {
        match self {
            Self::Section(section) => sections.push((section.id, area)),
            Self::Split { id, beside, ratio, parts } => {
                let (first, rect, second);
                if *beside {
                    let start = (area.left() + (area.width() - GAP) * ratio).round();
                    first = area.with_max_x(start);
                    rect = Rect::from_min_size(first.right_top(), vec2(GAP, area.height()));
                    second = area.with_min_x(start + GAP);
                } else {
                    let start = (area.top() + (area.height() - GAP) * ratio).round();
                    first = area.with_max_y(start);
                    rect = Rect::from_min_size(first.left_bottom(), vec2(area.width(), GAP));
                    second = area.with_min_y(start + GAP);
                }
                handles.push(Handle { split: *id, beside: *beside, rect, area });
                parts[0].arrange(first, sections, handles);
                parts[1].arrange(second, sections, handles);
            }
        }
    }

    fn set_ratio(&mut self, split: u64, new: f32) {
        if let Self::Split { id, ratio, parts, .. } = self {
            if *id == split {
                *ratio = new.clamp(0.15, 0.85);
            }
            parts.iter_mut().for_each(|part| part.set_ratio(split, new));
        }
    }
}

impl Layout {
    pub fn sections(&self) -> Vec<&Section> {
        let mut found = Vec::new();
        self.root.sections(&mut found);
        found
    }

    pub fn section(&self, id: u64) -> Option<&Section> {
        self.sections().into_iter().find(|s| s.id == id)
    }

    fn section_of(&self, tab: Id) -> Option<&Section> {
        self.sections().into_iter().find(|s| s.tabs.contains(&tab))
    }

    fn front_section(&mut self) -> &mut Section {
        let front = self.front;
        self.root.find(&|s| s.id == front).expect("a section is always in front")
    }

    pub fn front(&self) -> u64 {
        self.front
    }

    /// The session in front.
    pub fn current(&self) -> Option<Id> {
        self.section(self.front)?.shown
    }

    pub fn is_open(&self, tab: Id) -> bool {
        self.section_of(tab).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.current().is_none()
    }

    pub fn focus(&mut self, section: u64) {
        if self.section(section).is_some() {
            self.front = section;
        }
    }

    /// Brings a session in front, in a new tab if it has none.
    pub fn open(&mut self, tab: Id) {
        if let Some(section) = self.section_of(tab).map(|s| s.id) {
            self.front = section;
        } else {
            self.front_section().tabs.push(tab);
        }
        self.front_section().shown = Some(tab);
    }

    /// Opens a session in place of the last one opened this way, unless that is to be kept.
    pub fn peek(&mut self, tab: Id) {
        if !self.is_open(tab) {
            let section = self.front_section();
            let old = section.preview.replace(tab);
            match section.tabs.iter().position(|t| Some(*t) == old) {
                Some(place) => section.tabs[place] = tab,
                None => section.tabs.push(tab),
            }
        }
        self.open(tab);
    }

    /// The tab stays when another session is opened.
    pub fn keep(&mut self, tab: Id) {
        if let Some(section) = self.root.find(&|s| s.preview == Some(tab)) {
            section.preview = None;
        }
    }

    pub fn close(&mut self, tab: Id) {
        self.retain(|t| t != tab);
    }

    pub fn retain(&mut self, keep: impl Fn(Id) -> bool) {
        for tab in self.sections().iter().flat_map(|s| s.tabs.clone()).filter(|t| !keep(*t)).collect::<Vec<_>>() {
            if let Some(section) = self.root.find(&|s| s.tabs.contains(&tab)) {
                section.remove(tab);
            }
        }
        self.prune();
    }

    fn prune(&mut self) {
        let root = std::mem::replace(&mut self.root, Node::Section(Section::default()));
        self.root = root.pruned().unwrap_or(Node::Section(Section::default()));
        if self.section(self.front).is_none() {
            self.front = self.sections()[0].id;
        }
    }

    /// The tab after the shown one, in the same section.
    pub fn next(&self) -> Option<Id> {
        let section = self.section(self.front)?;
        let shown = section.tabs.iter().position(|t| Some(*t) == section.shown)?;
        Some(section.tabs[(shown + 1) % section.tabs.len()])
    }

    /// Whether putting a session there changes anything.
    pub fn can_put(&self, tab: Id, section: u64, place: Place) -> bool {
        let Some(target) = self.section(section) else { return false };
        let alone = target.tabs.iter().all(|t| *t == tab);
        match place {
            Place::Tab(at) => {
                target.tabs.iter().position(|t| *t == tab).is_none_or(|from| at != from && at != from + 1)
            }
            _ => !alone,
        }
    }

    /// Puts a session in a section, or in a new one beside it, and in front.
    pub fn put(&mut self, tab: Id, section: u64, place: Place) {
        if !self.can_put(tab, section, place) {
            return;
        }
        let from = self.section(section).and_then(|s| s.tabs.iter().position(|t| *t == tab));
        if let Some(old) = self.root.find(&|s| s.tabs.contains(&tab)) {
            old.remove(tab);
        }
        if let Place::Tab(at) = place {
            let target = self.root.find(&|s| s.id == section).unwrap();
            // The ones after it moved back.
            let at = if from.is_some_and(|from| from < at) { at - 1 } else { at };
            target.tabs.insert(at.min(target.tabs.len()), tab);
        } else {
            self.next_id += 2;
            let new = Section { id: self.next_id, tabs: vec![tab], ..Default::default() };
            self.root.split(section, self.next_id + 1, new, place);
        }
        self.open(tab);
        self.prune();
    }

    /// Where the sections are, and the bars between them.
    pub fn arrange(&self, area: Rect) -> (Vec<(u64, Rect)>, Vec<Handle>) {
        let (mut sections, mut handles) = (Vec::new(), Vec::new());
        self.root.arrange(area, &mut sections, &mut handles);
        (sections, handles)
    }

    pub fn set_ratio(&mut self, split: u64, ratio: f32) {
        self.root.set_ratio(split, ratio);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    fn tabs(layout: &Layout) -> Vec<Vec<Id>> {
        layout.sections().iter().map(|s| s.tabs.clone()).collect()
    }

    #[test]
    fn a_peeked_tab_is_replaced_until_it_is_kept() {
        let mut layout = Layout::default();
        layout.peek(1);
        layout.peek(2);
        assert_eq!((tabs(&layout), layout.current()), (vec![vec![2]], Some(2)));
        layout.keep(2);
        layout.peek(3);
        layout.peek(4);
        assert_eq!(tabs(&layout), [[2, 4]]);
        // Going back to a tab does not change it.
        layout.peek(2);
        layout.peek(5);
        assert_eq!(tabs(&layout), [[2, 5]]);
    }

    #[test]
    fn sections_split_in_all_directions_and_close_when_empty() {
        let mut layout = Layout::default();
        (1..=4).for_each(|tab| layout.open(tab));
        let first = layout.front();
        layout.put(2, first, Place::Right);
        assert_eq!((tabs(&layout), layout.current()), (vec![vec![1, 3, 4], vec![2]], Some(2)));
        let right = layout.front();
        layout.put(3, right, Place::Below);
        layout.put(4, first, Place::Left);
        assert_eq!(tabs(&layout), [[4], [1], [2], [3]]);

        let (sections, handles) = layout.arrange(Rect::from_min_size(pos2(0.0, 0.0), vec2(1006.0, 506.0)));
        let sizes: Vec<_> = sections.iter().map(|(_, r)| (r.width(), r.height())).collect();
        assert_eq!(sizes, [(247.0, 506.0), (247.0, 506.0), (500.0, 250.0), (500.0, 250.0)]);
        assert_eq!(handles.len(), 3);

        // New sessions go to the section in front, and closing it leaves the space to its neighbor.
        layout.open(3);
        layout.open(5);
        assert_eq!(tabs(&layout), [vec![4], vec![1], vec![2], vec![3, 5]]);
        layout.close(2);
        layout.close(4);
        assert_eq!(tabs(&layout), [vec![1], vec![3, 5]]);
        layout.retain(|_| false);
        assert!(layout.is_empty() && layout.sections().len() == 1);
        layout.open(6);
        assert_eq!(layout.current(), Some(6));
    }

    #[test]
    fn tabs_move_inside_and_between_sections() {
        let mut layout = Layout::default();
        (1..=3).for_each(|tab| layout.open(tab));
        let first = layout.front();
        assert!(!layout.can_put(1, first, Place::Tab(0)) && !layout.can_put(1, first, Place::Tab(1)));
        layout.put(1, first, Place::Tab(3));
        assert_eq!(tabs(&layout), [[2, 3, 1]]);
        layout.put(1, first, Place::Tab(0));
        assert_eq!(tabs(&layout), [[1, 2, 3]]);
        layout.put(3, first, Place::Right);
        let second = layout.front();
        // Alone in its section, there is nothing to split.
        assert!(!layout.can_put(3, second, Place::Left));
        layout.put(1, second, Place::Tab(0));
        assert_eq!((tabs(&layout), layout.next()), (vec![vec![2], vec![1, 3]], Some(3)));
        // The last tab of a section takes it away.
        layout.put(2, second, Place::Tab(9));
        assert_eq!((tabs(&layout), layout.current()), (vec![vec![1, 3, 2]], Some(2)));
    }

    #[test]
    fn each_section_has_its_preview() {
        let mut layout = Layout::default();
        [1, 2].into_iter().for_each(|tab| layout.open(tab));
        layout.put(2, layout.front(), Place::Right);
        layout.peek(3);
        layout.open(1);
        layout.peek(4);
        layout.peek(5);
        assert_eq!(tabs(&layout), [[1, 5], [2, 3]]);
    }
}
