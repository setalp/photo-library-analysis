use super::*;

type Ids = BTreeSet<String>;
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Choices {
    // Visibility belongs to observations. Setting it twice never creates
    // duplicate entries, even if a merge has since been undone.
    pub hidden: BTreeMap<String, u64>,
    pub late: Vec<Group>,
    #[serde(default)]
    visibility_actions: u64,
    pub edits: Vec<Change>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Change {
    pub sequence: u64,
    keep: String,
    after: Ids,
    before: Vec<Group>,
    supplemental: Vec<Group>,
    dismissed: Ids,
    // A name restored by identity-only Undo masks prior hides. A later
    // edit may clear the name or merge that animal with visible sightings.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    suspended_hides: BTreeMap<String, u64>,
}

#[derive(Default)]
pub(super) struct Constraints {
    veto: BTreeSet<(String, String)>,
    dismissed: BTreeSet<(String, String)>,
}
fn pair(a: &str, b: &str) -> (String, String) {
    if a < b {
        (a.into(), b.into())
    } else {
        (b.into(), a.into())
    }
}
impl Constraints {
    pub fn new(
        store: &Store,
        s: &State,
        detections: &BTreeMap<String, Detection>,
        links: &BTreeSet<(String, String)>,
    ) -> Result<Self> {
        let mut c = Self::default();
        let iou = duplicate_iou(store, s)?;
        for (a, b) in links {
            c.veto.insert(pair(a, b));
        }
        let mut sources = BTreeMap::<_, Vec<&Detection>>::new();
        for d in detections.values() {
            let rows = sources.entry(&d.source_id).or_default();
            for other in rows.iter() {
                if !compatible(d, other, iou) {
                    c.veto.insert(pair(&d.id, &other.id));
                }
            }
            rows.push(d);
        }
        for edit in &s.choices.edits {
            for a in &edit.after {
                for b in &edit.dismissed {
                    c.dismissed.insert(pair(a, b));
                }
            }
        }
        Ok(c)
    }
    pub fn invalid(&self, ids: &Ids) -> bool {
        self.veto
            .iter()
            .chain(&self.dismissed)
            .any(|(a, b)| ids.contains(a) && ids.contains(b))
    }
    pub fn conflicts(&self, left: &Ids, right: &Ids) -> bool {
        self.veto.iter().chain(&self.dismissed).any(|(a, b)| {
            (left.contains(a) && right.contains(b)) || (left.contains(b) && right.contains(a))
        })
    }
    pub fn describe(&self, owners: &BTreeMap<&String, usize>, groups: &mut [ReviewGroup]) {
        for (a, b) in self.veto.iter().chain(&self.dismissed) {
            if let (Some(&i), Some(&j)) = (owners.get(a), owners.get(b)) {
                if i == j {
                    groups[i].has_conflicting_sightings = true;
                    continue;
                }
                for (from, to) in [(i, j), (j, i)] {
                    let id = groups[to].id.clone();
                    groups[from].incompatible_groups.insert(id);
                }
                if self.dismissed.contains(&(a.clone(), b.clone())) {
                    groups[i].dismissed.insert(b.clone());
                    groups[j].dismissed.insert(a.clone());
                }
            }
        }
    }
}

impl State {
    fn reverse(&mut self) -> Result<()> {
        if let Some(change) = self.choices.edits.pop() {
            let pos = self
                .groups
                .iter()
                .position(|g| g.id == change.keep && g.members == change.after)
                .context("Animal membership changed")?;
            self.groups.remove(pos);
            self.groups.extend(change.before);
            self.choices.hidden.extend(change.suspended_hides);
            for group in change.supplemental {
                if group
                    .members
                    .iter()
                    .any(|m| self.choices.hidden.contains_key(m))
                {
                    self.choices.late.push(group);
                }
            }
        } else {
            // Only snapshots written by the original application take this path.
            self.groups = self.undo.pop().context("No animal feedback to undo")?;
        }
        // A name restored by Undo takes precedence over visibility. Keep the
        // hide attached to its members in case the name itself is undone.
        self.choices.late.retain(|g| {
            g.members
                .iter()
                .any(|m| self.choices.hidden.contains_key(m))
        });
        Ok(())
    }
    fn change(
        &mut self,
        request: &Feedback,
        current: &Review,
        late: Vec<Group>,
        event: &str,
    ) -> Result<()> {
        let find = |id: &str| {
            current
                .groups
                .iter()
                .find(|g| g.id == id)
                .context("Unknown or excluded animal review group")
        };
        let (keep, merging, label, dismissed) = match request {
            Feedback::Undo { .. } => return self.reverse(),
            Feedback::Visibility { groups, hidden, .. } => {
                ensure!(
                    !groups.is_empty()
                        && groups.len() <= MAX_REGIONS
                        && groups.iter().collect::<BTreeSet<_>>().len() == groups.len(),
                    "Choose distinct animal groups"
                );
                for id in groups {
                    let row = find(id)?;
                    ensure!(
                        *hidden != current.hidden.contains(id) && row.label.is_none(),
                        "Only unnamed animals can be hidden"
                    );
                    let group = self
                        .groups
                        .iter()
                        .chain(&late)
                        .find(|g| &g.id == id)
                        .context("Missing animal group")?;
                    // An explicit visibility decision supersedes even hides
                    // temporarily suspended by an older identity edit.
                    for change in &mut self.choices.edits {
                        change
                            .suspended_hides
                            .retain(|m, _| !group.members.contains(m));
                    }
                    self.choices.visibility_actions += 1;
                    if *hidden {
                        self.sequence += 1;
                        for member in &group.members {
                            self.choices.hidden.insert(member.clone(), self.sequence);
                        }
                        if !self.groups.iter().any(|g| &g.id == id) {
                            self.choices.late.push(group.clone());
                        }
                    } else {
                        self.sequence += 1;
                        self.choices
                            .hidden
                            .retain(|m, _| !group.members.contains(m));
                        self.choices.late.retain(|g| &g.id != id);
                    }
                }
                return Ok(());
            }
            Feedback::Edit {
                keep,
                merging,
                label,
                ..
            } => (keep, merging, label, Ids::new()),
            Feedback::Review {
                keep,
                merging,
                label,
                dismissed,
                ..
            } => (keep, merging, label, dismissed.clone()),
        };
        ensure!(
            self.sequence
                .saturating_sub(self.choices.visibility_actions)
                < 512,
            "Animal feedback history limit reached"
        );
        ensure!(
            !merging.is_empty() || label.is_some() || !dismissed.is_empty(),
            "Provide a name or select animals to merge"
        );
        let ids: Ids = merging.iter().chain([keep]).cloned().collect();
        ensure!(
            merging.len() <= MAX_REGIONS
                && ids.len() == merging.len() + 1
                && ids.is_disjoint(&dismissed),
            "Invalid animal merge selection"
        );
        let primary = find(keep)?;
        for id in ids.iter().chain(&dismissed) {
            let row = find(id)?;
            ensure!(
                !current.hidden.contains(id)
                    && primary.species == row.species
                    && !row.has_conflicting_sightings
                    // Dismissed groups are outside the merge. A conflict
                    // with one of the inputs is consistent with dismissal.
                    && (dismissed.contains(id) || row.incompatible_groups.is_disjoint(&ids)),
                "Incompatible animal sightings"
            );
        }
        if let Some(label) = label {
            ensure!(
                label.chars().count() <= 120 && !label.chars().any(char::is_control),
                "Animal name must be at most 120 ordinary characters"
            );
        }
        let before: Vec<_> = self
            .groups
            .iter()
            .filter(|g| ids.contains(&g.id))
            .cloned()
            .collect();
        let supplemental: Vec<_> = late
            .iter()
            .filter(|g| ids.contains(&g.id))
            .cloned()
            .collect();
        let selected: Vec<_> = before.iter().chain(&supplemental).collect();
        let mut result = (*selected
            .iter()
            .find(|g| &g.id == keep)
            .context("Missing animal group")?)
        .clone();
        result.members = selected
            .iter()
            .flat_map(|g| g.members.iter().cloned())
            .collect();
        let rejected = self
            .groups
            .iter()
            .chain(&late)
            .filter(|g| dismissed.contains(&g.id))
            .flat_map(|g| g.members.iter().cloned())
            .collect();
        if !merging.is_empty() {
            result.predecessors.extend(merging.iter().cloned());
            result.identity_assertion = Some(event.into());
            if label.is_none() {
                let mut names: Ids = current
                    .groups
                    .iter()
                    .filter(|g| ids.contains(&g.id))
                    .filter_map(|g| g.label.clone())
                    .collect();
                ensure!(names.len() <= 1, "Choose which name to keep");
                result.label = names.pop_first();
            }
        }
        if let Some(label) = label {
            result.label = (!label.trim().is_empty()).then(|| label.trim().into());
            result.label_assertion = Some(event.into());
        }
        let suspended_hides = result
            .members
            .iter()
            .filter_map(|id| self.choices.hidden.remove(id).map(|seq| (id.clone(), seq)))
            .collect();
        self.choices.late.retain(|g| !ids.contains(&g.id));
        self.groups.retain(|g| !ids.contains(&g.id));
        self.choices.edits.push(Change {
            sequence: self.sequence + 1,
            keep: keep.clone(),
            after: result.members.clone(),
            before,
            supplemental,
            dismissed: rejected,
            suspended_hides,
        });
        self.groups.push(result);
        Ok(())
    }
}

pub fn apply(store: &Store, request: &Feedback) -> Result<Review> {
    apply_mode(store, request, false)
}
pub(crate) fn apply_mode(store: &Store, request: &Feedback, compact: bool) -> Result<Review> {
    store.write(|tx| {
        crate::workflow::pipeline::ensure_identity_review_open(store)?;
        let current = compact_review(store)?;
        let expected = match request {
            Feedback::Edit {
                expected_revision, ..
            }
            | Feedback::Review {
                expected_revision, ..
            }
            | Feedback::Visibility {
                expected_revision, ..
            }
            | Feedback::Undo { expected_revision } => expected_revision,
        };
        ensure!(
            current.ready && &current.revision == expected,
            "Animal review changed. Reload before editing."
        );
        let mut saved = state(store)?.context("Animal preview missing")?;
        let detections = super::super::detections_for_review(store, 0)?
            .into_iter()
            .map(|d| (d.id.clone(), d))
            .collect();
        let late = supplement::view(store, &saved, &detections)?.groups;
        let event = format!(
            "animal-feedback-{}",
            hash(&(saved.sequence + 1, &current.revision, request))?
        );
        let prior = saved.sequence;
        saved.change(request, &current, late, &event)?;
        if saved.sequence == prior {
            saved.sequence += 1;
        }
        let audit = json!({
            "schema_version":"animal-feedback-event-2",
            "request":request,
            "before_revision":current.revision
        });
        tx.set(&event, &audit.to_string())?;
        tx.set(STATE, &serde_json::to_string(&saved)?)?;
        let after = read_review(store, compact)?;
        if let Feedback::Visibility { hidden: true, .. } = request {
            let same = current
                .groups
                .iter()
                .map(|g| (&g.id, &g.members))
                .eq(after.groups.iter().map(|g| (&g.id, &g.members)));
            ensure!(same, "Visibility would regroup animals");
        }
        Ok(after)
    })
}
