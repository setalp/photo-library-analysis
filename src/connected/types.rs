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
    /// Resolved from the complete saved OCR when assembling document facts.
    /// Keep the original field citations and saved extraction format intact.
    #[serde(skip)]
    pub subject_regions: Vec<String>,
    pub document_date: String,
    pub confidence: Option<f64>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship: Option<extraction::RelationStatement>,
}
