use super::{ReadSnapshot, Store, WriteSession};
use anyhow::Result;
use rusqlite::params;
use serde_json::Value;

pub(crate) type FeedbackRow = (i64, String, String);

impl Store {
    pub(crate) fn feedback_rows(&self) -> Result<Vec<FeedbackRow>> {
        self.snapshot()?.feedback_rows()
    }
}

impl ReadSnapshot<'_> {
    pub(crate) fn feedback_rows(&self) -> Result<Vec<FeedbackRow>> {
        let mut query = self
            .store
            .db
            .prepare("SELECT seq,action,body FROM feedback ORDER BY seq")?;
        Ok(query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

impl WriteSession<'_> {
    pub(crate) fn append_feedback(&self, action: &str, body: &Value) -> Result<()> {
        self.execute(
            "INSERT INTO feedback(action,body) VALUES(?,?)",
            params![action, serde_json::to_string(body)?],
        )?;
        Ok(())
    }
}
