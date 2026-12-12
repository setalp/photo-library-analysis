//! Named occasions (birthday, wedding, ...) recognized in captions and scene text.

pub(crate) fn kind(text: &str) -> Option<&'static str> {
    let text = text.to_lowercase();
    [
        ("Anniversary", &["anniversary", "वर्षगांठ", "सालगिरह"][..]),
        (
            "Birthday",
            &["birthday", "जन्मदिन", "blowing out candles"][..],
        ),
        ("Wedding", &["wedding", "marriage ceremony", "विवाह"][..]),
        (
            "Graduation",
            &["graduation", "commencement ceremony", "दीक्षांत"][..],
        ),
    ]
    .into_iter()
    .find(|(_, terms)| terms.iter().any(|term| text.contains(term)))
    .map(|(kind, _)| kind)
}

/// A caption describes what its author wrote. It can nominate a photo without
/// being treated as visual evidence or an attributed calendar entry.
pub(crate) fn caption_event(asset: &crate::model::Asset) -> bool {
    asset.metadata.values.iter().any(|v| {
        matches!(v.field.as_str(), "title" | "description" | "album")
            && v.value.as_str().is_some_and(|text| kind(text).is_some())
    })
}
