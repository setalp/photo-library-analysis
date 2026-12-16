use super::fingerprint;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const PERSON_APPEARANCE_VERSION: &str = "dossier-person-appearance-v2";
pub const PERSON_APPEARANCE_ROW_LIMIT: usize = 9;
pub const PERSON_APPEARANCE_DESCRIPTION_LIMIT: usize = 1024;
pub const PERSON_APPEARANCE_SCENE_LIMIT: usize = 1024;
pub const PERSON_APPEARANCE_DETAIL_LIMIT: usize = 280;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Person,
    Animal,
    DocumentSubject,
    Organization,
    Place,
    Episode,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubjectRef {
    pub kind: SubjectKind,
    pub id: String,
    pub generation: String,
    pub membership_revision: Option<String>,
}
impl SubjectRef {
    pub fn semantic_key(&self) -> (SubjectKind, &str, &str) {
        (self.kind, &self.id, &self.generation)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty() && !self.generation.is_empty(),
            "Empty subject identity"
        );
        ensure!(
            self.membership_revision
                .as_ref()
                .is_none_or(|s| !s.is_empty()),
            "Empty membership revision"
        );
        ensure!(
            matches!(self.kind, SubjectKind::Person | SubjectKind::Animal)
                || self.membership_revision.is_none(),
            "Only person/animal bindings have membership revisions"
        );
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyKind {
    Observed,
    Predicted,
    Alias,
    Membership,
    Entity,
    Policy,
    UserCorrection,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub id: String,
    pub revision: String,
    pub kind: DependencyKind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingReliability {
    Ambiguous,
    ProposedMultisignal,
    SourceBound,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageState {
    Assessed,
    Partial,
    NotAssessed,
    NoEvidence,
    Unavailable,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainCoverage {
    pub state: CoverageState,
    pub reason: String,
    pub examined_sources: usize,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderState {
    Available { version: String },
    Unavailable { reason: String },
    Partial { version: String, reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonthDay {
    pub month: u8,
    pub day: u8,
}
impl MonthDay {
    fn validate(&self) -> Result<()> {
        let days = match self.month {
            2 => 29,
            4 | 6 | 9 | 11 => 30,
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            _ => 0,
        };
        ensure!(self.day > 0 && self.day <= days, "Invalid month/day");
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "precision", rename_all = "snake_case", deny_unknown_fields)]
pub enum DateValue {
    Day {
        year: i32,
        month: u8,
        day: u8,
        calendar: String,
        source_offset: Option<String>,
    },
    Month {
        year: i32,
        month: u8,
        calendar: String,
    },
    Year {
        year: i32,
        calendar: String,
    },
    RecurringWindow {
        start: MonthDay,
        end: MonthDay,
        wraps_year: bool,
        calendar: String,
        conversion_provenance: Option<String>,
    },
    Unknown {
        literal: Option<String>,
        calendar: Option<String>,
    },
}
impl DateValue {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Day {
                year,
                month,
                day,
                calendar,
                ..
            } => {
                ensure!(
                    calendar == "gregorian",
                    "Unconverted non-Gregorian date must retain its literal"
                );
                ensure!(
                    chrono::NaiveDate::from_ymd_opt(*year, (*month).into(), (*day).into())
                        .is_some(),
                    "Invalid Gregorian date"
                );
            }
            Self::Month {
                month, calendar, ..
            } => ensure!(
                (1..=12).contains(month) && calendar == "gregorian",
                "Invalid Gregorian month"
            ),
            Self::Year { calendar, .. } => ensure!(calendar == "gregorian", "Unconverted calendar"),
            Self::RecurringWindow {
                start,
                end,
                wraps_year,
                calendar,
                conversion_provenance,
            } => {
                start.validate()?;
                end.validate()?;
                ensure!(
                    calendar == "gregorian"
                        && conversion_provenance
                            .as_ref()
                            .is_some_and(|s| !s.is_empty()),
                    "Recurrence needs Gregorian provenance"
                );
                ensure!(
                    *wraps_year == ((start.month, start.day) > (end.month, end.day)),
                    "Incorrect recurrence year wrap"
                );
            }
            Self::Unknown { .. } => {}
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Period {
    pub start: Option<DateValue>,
    pub end: Option<DateValue>,
}
impl Period {
    pub fn validate(&self) -> Result<()> {
        for date in [&self.start, &self.end].into_iter().flatten() {
            date.validate()?;
        }
        let parts = |d: &DateValue| match d {
            DateValue::Day {
                year, month, day, ..
            } => Some((*year, Some(*month), Some(*day))),
            DateValue::Month { year, month, .. } => Some((*year, Some(*month), None)),
            DateValue::Year { year, .. } => Some((*year, None, None)),
            _ => None,
        };
        if let (Some(start), Some(end)) = (&self.start, &self.end)
            && let (Some(a), Some(b)) = (parts(start), parts(end))
        {
            ensure!(a.0 <= b.0, "Period ends before it starts");
            if a.0 == b.0 && a.1.is_some() && b.1.is_some() {
                ensure!(a.1 <= b.1, "Period ends before it starts");
                if a.1 == b.1 && a.2.is_some() && b.2.is_some() {
                    ensure!(a.2 <= b.2, "Period ends before it starts");
                }
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeriodSegment {
    pub id: String,
    pub observed: Period,
    pub effective: Period,
    pub evidence_ids: BTreeSet<String>,
    pub source_ids: BTreeSet<String>,
    pub predecessors: BTreeSet<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityLineage {
    pub predecessors: Vec<SubjectRef>,
    pub successors: Vec<SubjectRef>,
    pub reason: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alias {
    pub literal: String,
    pub normalized: String,
    pub evidence_ids: BTreeSet<String>,
    pub dependencies: BTreeSet<Dependency>,
}
impl Alias {
    pub fn id(&self, subject: &SubjectRef) -> Result<String> {
        Ok(format!(
            "alias-{}",
            fingerprint(&(subject.semantic_key(), &self.normalized))?
        ))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityOrigin {
    FaceCluster,
    Documentary,
    AnimalCluster,
    AnimalObservation,
    Geographic,
    SourceOrganization,
    Episode,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DossierEntity {
    pub subject: SubjectRef,
    pub entity_revision: String,
    pub display_label: String,
    pub aliases: Vec<Alias>,
    pub origin: EntityOrigin,
    pub owner: bool,
    pub source_subject_links: BTreeSet<Dependency>,
    pub thumbnail_source: Option<String>,
    pub distinct_days: usize,
    pub coverage: BTreeMap<String, DomainCoverage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Predicate {
    PartnerOf,
    SpouseOf,
    ParentOf,
    SiblingOf,
    RelativeOf,
    FriendOf,
    ColleagueOf,
    SchoolConnection,
    CaregiverOf,
    HouseholdConnection,
    UnresolvedConnection,
    SameSubjectAs,
    LivesAt,
    WorksAtSite,
    StudiesAtSite,
    Visits,
    EmployedBy,
    JobTitle,
    EnrolledAt,
    Qualification,
    TravelAttendance,
    PlannedTravel,
    BirthdayWindow,
    DateOfBirth,
    AnniversaryWindow,
    WeddingDate,
    Occasion,
    IdentityField,
    HouseholdAnimal,
    AnimalAssociation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Polarity {
    Positive,
    Negative,
    Neutral,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextFeature {
    ScenePresence,
    DomesticScene,
    WorkplaceScene,
    EducationalScene,
    IdentityCorroboration,
    Copresence,
    DomesticRoutine,
    PairedTravel,
    Celebration,
    ProfessionalInteraction,
    EducationalInteraction,
    SocialInteraction,
    Caregiving,
    AnimalInteraction,
    GeographicRecurrence,
    CelebrantAction,
    /// The person belongs to a recurring group of named people photographed
    /// together in a compact period of the owner's library (see `circles`).
    LibraryCircle,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EvidenceFeature {
    /// Saved visible cues bound to the physically observed actor. These are not
    /// relationship, demographic, occupation, or identity conclusions.
    PersonAppearance {
        subject: SubjectRef,
        description: String,
        clothing: String,
        action: String,
        expression: String,
        interaction: String,
        with_subject: Option<SubjectRef>,
        scene: String,
    },
    /// An explicit user annotation, never a quotation attributed to a photo.
    UserAssertion {
        correction_id: String,
        predicate: Predicate,
        subject: SubjectRef,
        object: Option<SubjectRef>,
        #[serde(rename = "assertion")]
        value: CandidateValue,
        polarity: Polarity,
        literal: String,
    },
    Statement {
        predicate: Predicate,
        subject: SubjectRef,
        object: Option<SubjectRef>,
        polarity: Polarity,
        literal: String,
        speaker: Option<SubjectRef>,
    },
    Context {
        feature: ContextFeature,
        subjects: Vec<SubjectRef>,
        polarity: Polarity,
    },
    LiteralField {
        field: String,
        literal: String,
        normalized: Option<String>,
        subject: SubjectRef,
        document_role: String,
    },
    Date {
        value: DateValue,
        subject: Option<SubjectRef>,
        role: String,
    },
    SourceText {
        literal: String,
        source_kind: String,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRegion {
    pub source_id: String,
    pub region_id: Option<String>,
    pub bbox: Option<[f64; 4]>,
    pub utf8_span: Option<[usize; 2]>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceRecord {
    pub id: String,
    pub feature: EvidenceFeature,
    pub producer_version: String,
    pub sources: Vec<SourceRegion>,
    pub root_sources: BTreeSet<String>,
    pub copy_units: BTreeSet<String>,
    pub episode_units: BTreeSet<String>,
    pub dependencies: BTreeSet<Dependency>,
    pub binding: BindingReliability,
    pub transcription: TranscriptionQuality,
    pub observed: Period,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionQuality {
    NotApplicable,
    LiteralSource,
    SupportedOcr,
    UncertainOcr,
}
impl EvidenceRecord {
    pub fn content_id(&self) -> Result<String> {
        Ok(format!(
            "ev-{}",
            fingerprint(&(
                &self.feature,
                &self.producer_version,
                &self.sources,
                &self.root_sources,
                &self.copy_units,
                &self.episode_units,
                &self.dependencies,
                self.binding,
                self.transcription,
                &self.observed
            ))?
        ))
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.id == self.content_id()?, "Evidence digest mismatch");
        ensure!(
            !self.sources.is_empty() && !self.root_sources.is_empty(),
            "Evidence has no source"
        );
        for source in &self.sources {
            ensure!(
                self.root_sources.contains(&source.source_id),
                "Source outside root closure"
            );
            if let Some([x, y, w, h]) = source.bbox {
                ensure!(
                    [x, y, w, h]
                        .iter()
                        .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                        && w > 0.0
                        && h > 0.0
                        && x + w <= 1.000001
                        && y + h <= 1.000001,
                    "Invalid oriented region extent"
                );
            }
            if let Some([start, end]) = source.utf8_span {
                ensure!(start < end, "Invalid source span");
            }
        }
        match &self.feature {
            EvidenceFeature::PersonAppearance {
                subject,
                description,
                clothing,
                action,
                expression,
                interaction,
                with_subject,
                scene,
            } => {
                subject.validate()?;
                ensure!(
                    subject.kind == SubjectKind::Person,
                    "Visual actor must be a person"
                );
                if let Some(other) = with_subject {
                    other.validate()?;
                    ensure!(
                        other.kind == SubjectKind::Person
                            && other.id != subject.id
                            && !interaction.trim().is_empty(),
                        "Invalid visual interaction target"
                    );
                }
                ensure!(
                    [description, clothing, action, expression, interaction]
                        .iter()
                        .any(|s| !s.trim().is_empty()),
                    "Empty person appearance"
                );
                ensure!(
                    description.chars().count() <= PERSON_APPEARANCE_DESCRIPTION_LIMIT
                        && scene.chars().count() <= PERSON_APPEARANCE_SCENE_LIMIT
                        && [clothing, action, expression, interaction]
                            .iter()
                            .all(|s| s.chars().count() <= PERSON_APPEARANCE_DETAIL_LIMIT)
                        && [
                            description,
                            clothing,
                            action,
                            expression,
                            interaction,
                            scene
                        ]
                        .iter()
                        .all(|s| !s.chars().any(char::is_control)),
                    "Invalid person appearance text bounds"
                );
            }
            EvidenceFeature::UserAssertion {
                correction_id,
                subject,
                object,
                value,
                literal,
                ..
            } => {
                ensure!(
                    !correction_id.is_empty() && !literal.trim().is_empty(),
                    "Invalid user annotation"
                );
                ensure!(self.dependencies.iter().any(|d| d.id==*correction_id && d.kind==DependencyKind::UserCorrection),"User annotation lacks its edit dependency");
                subject.validate()?;
                if let Some(object) = object {
                    object.validate()?;
                }
                if let CandidateValue::Date { value } = value {
                    value.validate()?;
                }
            }
            EvidenceFeature::Statement {
                subject,
                object,
                speaker,
                literal,
                ..
            } => {
                subject.validate()?;
                for binding in [object, speaker].into_iter().flatten() {
                    binding.validate()?;
                }
                ensure!(
                    !literal.trim().is_empty(),
                    "Statement has no literal source"
                );
            }
            EvidenceFeature::Context { subjects, .. } => {
                ensure!(!subjects.is_empty(), "Context has no subjects");
                for subject in subjects {
                    subject.validate()?;
                }
            }
            EvidenceFeature::LiteralField {
                subject, literal, ..
            } => {
                subject.validate()?;
                ensure!(!literal.is_empty(), "Empty literal field");
            }
            EvidenceFeature::Date { value, subject, .. } => {
                value.validate()?;
                if let Some(subject) = subject {
                    subject.validate()?;
                }
            }
            EvidenceFeature::SourceText { literal, .. } => {
                ensure!(!literal.trim().is_empty(), "Empty source text")
            }
        }
        self.observed.validate()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Assessment {
    Supported,
    Plausible,
    Unsupported,
    Contradicted,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CandidateValue {
    Role,
    Date {
        value: DateValue,
    },
    Literal {
        field: String,
        value: String,
        document_role: String,
    },
    Association {
        status: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub id: String,
    pub predicate: Predicate,
    pub subject: SubjectRef,
    pub object: Option<SubjectRef>,
    pub value: CandidateValue,
    pub role_group: String,
    pub compatible_with: BTreeSet<String>,
    pub support: BTreeSet<String>,
    pub opposition: BTreeSet<String>,
    pub binding: BindingReliability,
    pub assessment: Assessment,
    pub assessment_method: String,
    pub assessment_reason: String,
    pub evidence_tier: u8,
    pub net_independent_support: i64,
    pub leading: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_preference: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Derivation {
    pub input_hash: String,
    pub dependencies: BTreeSet<Dependency>,
    pub policy_version: String,
    pub model_version: String,
    pub prompt_version: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prediction {
    pub id: String,
    pub revision: String,
    pub domain: String,
    pub semantic_slot: String,
    pub subjects: Vec<SubjectRef>,
    pub period: PeriodSegment,
    pub candidates: Vec<Candidate>,
    pub derivation: Derivation,
    pub wording: String,
    pub detail: String,
    pub source_examples: Vec<String>,
}
impl Prediction {
    pub fn semantic_id(&self) -> Result<String> {
        Ok(format!(
            "prediction-{}",
            fingerprint(&(
                &self.domain,
                &self.semantic_slot,
                self.subjects
                    .iter()
                    .map(SubjectRef::semantic_key)
                    .collect::<Vec<_>>(),
                &self.period.id
            ))?
        ))
    }
    pub fn analytical_revision(&self) -> Result<String> {
        fingerprint(&(
            &self.id,
            &self.subjects,
            &self.period,
            &self.candidates,
            &self.derivation,
        ))
    }
    pub fn validate(&self, evidence: &BTreeMap<String, EvidenceRecord>) -> Result<()> {
        ensure!(
            self.id == self.semantic_id()? && self.revision == self.analytical_revision()?,
            "Prediction identity/revision mismatch"
        );
        self.period.observed.validate()?;
        self.period.effective.validate()?;
        ensure!(
            self.period
                .evidence_ids
                .iter()
                .all(|id| evidence.contains_key(id)),
            "Period cites unknown evidence"
        );
        let cited: BTreeSet<_> = self
            .candidates
            .iter()
            .flat_map(|c| c.support.iter().chain(&c.opposition))
            .collect();
        let sources: BTreeSet<_> = cited
            .iter()
            .filter_map(|id| evidence.get(*id))
            .flat_map(|r| r.root_sources.iter())
            .collect();
        ensure!(
            self.source_examples.iter().all(|s| sources.contains(s))
                && self.period.source_ids.iter().all(|s| sources.contains(s)),
            "Prediction source outside cited closure"
        );
        for s in &self.subjects {
            s.validate()?;
        }
        let ids: BTreeSet<_> = self.candidates.iter().map(|c| c.id.as_str()).collect();
        ensure!(
            ids.len() == self.candidates.len(),
            "Duplicate candidate IDs"
        );
        for c in &self.candidates {
            ensure!(
                self.subjects.contains(&c.subject)
                    && c.object.as_ref().is_none_or(|s| self.subjects.contains(s)),
                "Candidate direction/scope mismatch"
            );
            ensure!(
                c.support
                    .iter()
                    .chain(&c.opposition)
                    .all(|id| evidence.contains_key(id)),
                "Unknown candidate evidence"
            );
            for (refs, polarity) in [
                (&c.support, Polarity::Positive),
                (&c.opposition, Polarity::Negative),
            ] {
                for id in refs {
                    let row = &evidence[id];
                    ensure!(
                        c.binding <= row.binding,
                        "Candidate overstates attribution reliability"
                    );
                    ensure!(
                        supports_candidate(row, c, polarity),
                        "Evidence polarity, direction or role does not support candidate"
                    );
                }
            }
            ensure!(
                !c.leading || !c.support.is_empty(),
                "Leading candidate has no support"
            );
            ensure!(
                c.compatible_with
                    .iter()
                    .all(|id| ids.contains(id.as_str()) && id != &c.id),
                "Invalid compatible candidate"
            );
            if let CandidateValue::Date { value } = &c.value {
                value.validate()?;
            }
        }
        Ok(())
    }
}

pub(crate) fn supports_candidate(
    row: &EvidenceRecord,
    candidate: &Candidate,
    polarity: Polarity,
) -> bool {
    use ContextFeature as F;
    use Predicate as P;
    match &row.feature {
        EvidenceFeature::UserAssertion {
            predicate,
            subject,
            object,
            value,
            polarity: p,
            ..
        } => {
            *p == polarity
                && *predicate == candidate.predicate
                && *subject == candidate.subject
                && *object == candidate.object
                && *value == candidate.value
        }
        EvidenceFeature::Statement {
            predicate,
            subject,
            object,
            polarity: p,
            ..
        } => {
            *p == polarity
                && if candidate.predicate == P::UnresolvedConnection {
                    polarity == Polarity::Positive
                        && candidate.object.as_ref().is_some_and(|other| {
                            (candidate.subject == *subject && Some(other) == object.as_ref())
                                || (other == subject && object.as_ref() == Some(&candidate.subject))
                        })
                } else {
                    candidate.predicate == *predicate
                        && candidate.subject == *subject
                        && candidate.object == *object
                }
        }
        EvidenceFeature::Context {
            feature,
            subjects,
            polarity: p,
        } => {
            *p == polarity
                && subjects.contains(&candidate.subject)
                && candidate
                    .object
                    .as_ref()
                    .is_none_or(|s| subjects.contains(s))
                // Guess-first policy: being pictured together is admissible
                // (weak) support for any personal role; the comparison ranks them.
                && (*feature == F::Copresence
                    && polarity == Polarity::Positive
                    && candidate.object.is_some()
                    && matches!(
                        candidate.predicate,
                        P::PartnerOf
                            | P::SpouseOf
                            | P::ParentOf
                            | P::SiblingOf
                            | P::RelativeOf
                            | P::FriendOf
                            | P::ColleagueOf
                            | P::SchoolConnection
                    )
                    || match candidate.predicate {
                    P::UnresolvedConnection => polarity == Polarity::Positive,
                    P::ColleagueOf => {
                        matches!(feature, F::ProfessionalInteraction | F::LibraryCircle)
                    }
                    P::SchoolConnection => {
                        matches!(feature, F::EducationalInteraction | F::LibraryCircle)
                    }
                    P::FriendOf => matches!(
                        feature,
                        F::SocialInteraction
                            | F::DomesticRoutine
                            | F::PairedTravel
                            | F::Celebration
                            | F::LibraryCircle
                    ),
                    P::PartnerOf | P::RelativeOf | P::HouseholdConnection => matches!(
                        feature,
                        F::DomesticRoutine | F::PairedTravel | F::Celebration
                    ),
                    P::ParentOf | P::CaregiverOf => false, // Interaction direction needs a typed statement.
                    P::Visits | P::TravelAttendance => {
                        matches!(feature, F::ScenePresence | F::GeographicRecurrence)
                    }
                    // A GPS routine is admissible (weak) support for a place role.
                    P::LivesAt => matches!(feature, F::DomesticScene | F::GeographicRecurrence),
                    P::WorksAtSite => {
                        matches!(feature, F::WorkplaceScene | F::GeographicRecurrence)
                    }
                    P::AnimalAssociation | P::HouseholdAnimal => *feature == F::AnimalInteraction,
                    P::SameSubjectAs => *feature == F::IdentityCorroboration,
                    _ => false,
                })
        }
        EvidenceFeature::LiteralField {
            subject,
            field,
            literal,
            ..
        } => {
            polarity == Polarity::Positive
                && *subject == candidate.subject
                && matches!(&candidate.value, CandidateValue::Literal { field: f, value, .. } if f == field && value == literal)
        }
        EvidenceFeature::Date { subject, value, .. } => {
            polarity == Polarity::Positive
                && subject.as_ref() == Some(&candidate.subject)
                && matches!(&candidate.value, CandidateValue::Date { value: v } if v == value)
        }
        EvidenceFeature::PersonAppearance { subject, .. } => {
            polarity == Polarity::Positive
                && matches!(
                    candidate.predicate,
                    P::PartnerOf
                        | P::ParentOf
                        | P::SiblingOf
                        | P::RelativeOf
                        | P::FriendOf
                        | P::ColleagueOf
                        | P::SchoolConnection
                        | P::CaregiverOf
                )
                && (subject == &candidate.subject || candidate.object.as_ref() == Some(subject))
        }
        EvidenceFeature::SourceText { .. } => false,
    }
}

/// Revision-spanning cycles are invalid too: an alias cannot launder its
/// originating predicted link into evidence by referring to an older revision.
pub fn validate_dependencies(graph: &BTreeMap<String, BTreeSet<Dependency>>) -> Result<()> {
    fn visit<'a>(
        id: &'a str,
        graph: &'a BTreeMap<String, BTreeSet<Dependency>>,
        active: &mut BTreeSet<&'a str>,
        done: &mut BTreeSet<&'a str>,
    ) -> Result<()> {
        if done.contains(id) {
            return Ok(());
        }
        ensure!(active.insert(id), "Cyclic prediction dependency: {id}");
        if let Some(deps) = graph.get(id) {
            for dep in deps {
                // A membership version is an independent input, not an edge
                // back to the entity's aliases/source-subject derivation.
                if matches!(
                    dep.kind,
                    DependencyKind::Membership | DependencyKind::Policy
                ) {
                    continue;
                }
                visit(&dep.id, graph, active, done)?;
            }
        }
        active.remove(id);
        done.insert(id);
        Ok(())
    }
    let mut done = BTreeSet::new();
    for id in graph.keys() {
        visit(id, graph, &mut BTreeSet::new(), &mut done)?;
    }
    Ok(())
}
