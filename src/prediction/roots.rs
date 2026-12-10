use std::collections::BTreeMap;

/// Path-compressed disjoint sets with deterministic labels, without rescanning
/// every existing source whenever a copy or episode connects two components.
#[derive(Default)]
pub(super) struct Roots {
    ids: BTreeMap<String, usize>,
    parents: Vec<usize>,
    sizes: Vec<usize>,
    labels: Vec<String>,
}
impl Roots {
    fn insert(&mut self, key: &str) -> usize {
        if let Some(i) = self.ids.get(key) {
            return *i;
        }
        let i = self.parents.len();
        self.parents.push(i);
        self.sizes.push(1);
        self.labels.push(key.into());
        self.ids.insert(key.into(), i);
        i
    }
    fn find(&mut self, mut i: usize) -> usize {
        while self.parents[i] != i {
            self.parents[i] = self.parents[self.parents[i]];
            i = self.parents[i];
        }
        i
    }
    pub fn join(&mut self, left: &str, right: &str) {
        let a = self.insert(left);
        let b = self.insert(right);
        let mut a = self.find(a);
        let mut b = self.find(b);
        if a == b {
            return;
        }
        if self.sizes[a] < self.sizes[b] {
            std::mem::swap(&mut a, &mut b);
        }
        self.parents[b] = a;
        self.sizes[a] += self.sizes[b];
        self.labels[a] = self.labels[a].clone().min(self.labels[b].clone());
    }
    pub fn label(&mut self, key: &str) -> String {
        let i = self.insert(key);
        let root = self.find(i);
        self.labels[root].clone()
    }
}
