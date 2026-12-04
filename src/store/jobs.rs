use super::{ReadSnapshot, Store, WriteSession};
use anyhow::Result;
use rusqlite::params;
use serde_json::Value;

pub(crate) struct CompletedJob {
    pub asset: String,
    pub body: String,
    pub raw: Option<String>,
}

impl WriteSession<'_> {
    pub(crate) fn save_inference_response(&self, id: &str, response: &Value) -> Result<()> {
        let raw = response.to_string();
        self.execute("INSERT INTO inference_attempts(job_id,attempt,raw) SELECT id,attempts,? FROM visual_jobs WHERE id=?",params![raw,id])?;
        self.execute("UPDATE visual_jobs SET raw=? WHERE id=?", params![raw, id])?;
        Ok(())
    }
    pub(crate) fn save_inference_result(&self, id: &str, result: Result<Value>) -> Result<()> {
        let (status, body, error) = match result {
            Ok(body) => ("done", Some(body.to_string()), None),
            Err(error) => ("failed", None, Some(format!("{error:#}"))),
        };
        self.execute("UPDATE inference_attempts SET body=?,error=? WHERE job_id=? AND attempt=(SELECT attempts FROM visual_jobs WHERE id=?)",params![body,error,id,id])?;
        self.execute(
            "UPDATE visual_jobs SET status=?,body=?,error=? WHERE id=?",
            params![status, body, error, id],
        )?;
        Ok(())
    }
}

impl Store {
    pub(crate) fn completed_jobs(
        &self,
        phase: &str,
        version: Option<&str>,
        include_raw: bool,
    ) -> Result<Vec<CompletedJob>> {
        self.snapshot()?.completed_jobs(phase, version, include_raw)
    }
}

impl ReadSnapshot<'_> {
    pub(crate) fn completed_jobs(
        &self,
        phase: &str,
        version: Option<&str>,
        include_raw: bool,
    ) -> Result<Vec<CompletedJob>> {
        let mut query = self.store.db.prepare("SELECT asset,body,CASE WHEN ?3 THEN raw ELSE NULL END FROM visual_jobs WHERE phase=?1 AND status='done' AND (?2 IS NULL OR version=?2) ORDER BY asset")?;
        Ok(query
            .query_map(params![phase, version, include_raw], |r| {
                Ok(CompletedJob {
                    asset: r.get(0)?,
                    body: r.get(1)?,
                    raw: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}
