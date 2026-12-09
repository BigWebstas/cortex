//! Service methods for pinned, shareable investigations.

use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::*;
use crate::db::{NewSavedInvestigation, SavedInvestigation};

static SAVED_ID_SEQ: AtomicU64 = AtomicU64::new(1);

const MAX_TITLE_CHARS: usize = 160;
const MAX_PROMPT_CHARS: usize = 2000;
const MAX_HINT_CHARS: usize = 128;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSavedInvestigationRequest {
    pub title: Option<String>,
    pub prompt: String,
    pub host: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedInvestigationsResponse {
    pub items: Vec<SavedInvestigation>,
}

impl CortexService {
    pub async fn list_saved_investigations(&self) -> ServiceResult<SavedInvestigationsResponse> {
        let items = self
            .run_db("saved_investigations.list", |pool| {
                db::list_saved_investigations(
                    pool,
                    db::saved_investigations::MAX_SAVED_INVESTIGATIONS,
                )
            })
            .await?;
        Ok(SavedInvestigationsResponse { items })
    }

    pub async fn get_saved_investigation(&self, id: String) -> ServiceResult<SavedInvestigation> {
        let id = id.trim().to_string();
        if id.is_empty() || id.len() > 64 {
            return Err(ServiceError::InvalidInput(
                "invalid saved investigation id".into(),
            ));
        }
        let found = self
            .run_db("saved_investigations.get", move |pool| {
                db::get_saved_investigation(pool, &id)
            })
            .await?;
        found.ok_or_else(|| ServiceError::NotFound("saved investigation not found".into()))
    }

    pub async fn create_saved_investigation(
        &self,
        req: CreateSavedInvestigationRequest,
    ) -> ServiceResult<SavedInvestigation> {
        let prompt = req.prompt.trim().to_string();
        if prompt.is_empty() {
            return Err(ServiceError::InvalidInput(
                "prompt must not be empty".into(),
            ));
        }
        if prompt.chars().count() > MAX_PROMPT_CHARS {
            return Err(ServiceError::InvalidInput(format!(
                "prompt exceeds {MAX_PROMPT_CHARS} chars"
            )));
        }
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| prompt.chars().take(80).collect());
        if title.chars().count() > MAX_TITLE_CHARS {
            return Err(ServiceError::InvalidInput(format!(
                "title exceeds {MAX_TITLE_CHARS} chars"
            )));
        }
        let clean_opt = |value: Option<String>, label: &str| -> ServiceResult<Option<String>> {
            match value
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                Some(v) if v.chars().count() > MAX_HINT_CHARS => Err(ServiceError::InvalidInput(
                    format!("{label} exceeds {MAX_HINT_CHARS} chars"),
                )),
                other => Ok(other),
            }
        };
        let host = clean_opt(req.host, "host")?;
        let since = clean_opt(req.since, "since")?;
        let until = clean_opt(req.until, "until")?;

        let seq = SAVED_ID_SEQ.fetch_add(1, Ordering::Relaxed);
        let now_ns = Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let digest = Sha256::digest(format!("{now_ns}:{seq}:{title}:{prompt}").as_bytes());
        let id = hex::encode(&digest[..8]);
        let new_item = NewSavedInvestigation {
            id,
            title,
            prompt,
            host,
            since,
            until,
        };
        self.run_db("saved_investigations.create", move |pool| {
            db::insert_saved_investigation(pool, &new_item)
        })
        .await
    }

    pub async fn delete_saved_investigation(&self, id: String) -> ServiceResult<()> {
        let id = id.trim().to_string();
        if id.is_empty() || id.len() > 64 {
            return Err(ServiceError::InvalidInput(
                "invalid saved investigation id".into(),
            ));
        }
        let deleted = self
            .run_db("saved_investigations.delete", move |pool| {
                db::delete_saved_investigation(pool, &id)
            })
            .await?;
        if !deleted {
            return Err(ServiceError::NotFound(
                "saved investigation not found".into(),
            ));
        }
        Ok(())
    }
}
