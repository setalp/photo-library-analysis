use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fact {
    pub id: String,
    pub source: String,
    pub regions: Vec<String>,
    pub kind: String,
    pub label: String,
    pub value: String,
    pub quote: String,
    pub subject: String,
    pub subject_quote: String,
    pub document_date: String,
    pub confidence: Option<f64>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship: Option<extraction::RelationStatement>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entity {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub owner: bool,
    pub signature: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claim {
    pub id: String,
    pub domain: String,
    pub predicate: String,
    pub subjects: Vec<String>,
    pub title: String,
    pub detail: String,
    pub status: String,
    pub period: String,
    pub source_ids: Vec<String>,
    pub fact_ids: Vec<String>,
    pub support: Value,
    pub alternatives: Vec<String>,
    pub contradictions: Vec<String>,
    pub attribution: String,
    pub transcription: String,
    pub sensitive: bool,
    pub basis: String,
    pub review: Option<Value>,
    #[serde(default)]
    pub best_guess: Option<guesses::Guess>,
    #[serde(default)]
    pub context: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub version: String,
    pub revision: String,
    pub coverage: Value,
    pub entities: Vec<Entity>,
    pub claims: Vec<Claim>,
    pub facts: Vec<Fact>,
    pub gaps: Vec<String>,
}

/// Engine-authored evidence shared by comparison rules, model selection and readers.
/// Its serialized field names are the existing publication format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EvidenceRow {
    pub text: String,
    pub examples: Vec<String>,
    pub sources: BTreeSet<String>,
}
impl EvidenceRow {
    pub fn valid(&self) -> bool {
        !self.text.trim().is_empty()
            && !self.examples.is_empty()
            && self.examples.iter().all(|id| self.sources.contains(id))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ComparisonSection {
    Circle,
    Groups,
    Bases,
    Chapters,
    Calendar,
    Interests,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ComparisonKind {
    #[serde(rename = "cross_episode_question")]
    CrossEpisode,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ComparisonContext {
    pub kind: ComparisonKind,
    pub section: ComparisonSection,
    pub priority: usize,
    pub evidence: Vec<EvidenceRow>,
    // Domain-specific comparisons retain their existing fields while the shared
    // evidence contract is checked once at the publication/model boundary.
    #[serde(flatten)]
    pub details: BTreeMap<String, Value>,
}
impl Claim {
    pub(crate) fn comparison_context(&self) -> Result<ComparisonContext> {
        ensure!(self.predicate == questions::KIND, "Not a comparison claim");
        let context: ComparisonContext = serde_json::from_value(self.context.clone())
            .context("Invalid comparison evidence context")?;
        ensure!(
            !context.evidence.is_empty() && context.evidence.iter().all(EvidenceRow::valid),
            "Comparison evidence needs text and citations within its source scope"
        );
        let sources: BTreeSet<_> = self.source_ids.iter().collect();
        ensure!(
            context
                .evidence
                .iter()
                .all(|row| row.sources.iter().all(|id| sources.contains(id))),
            "Comparison evidence cites sources outside its claim"
        );
        Ok(context)
    }
}
