//! The character's file of a run, for the `saved.*` names ([`super::query::SAVED_NAMES`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use d2_formats::d2s::D2s;
use serde_json::{json, Value};

use crate::app::autoplay_host::Host;
use crate::app::save::FileStore;
use crate::app::single_player::LiveData;
use crate::ui::front_end::screens::char_select::read_header;

/// The file's name in the artifacts folder.
const FILE: &str = "saved.d2s";

/// The file the server saves the character to.
pub(super) struct SaveFile {
    path: PathBuf,
    live: Arc<LiveData>,
    difficulty: u8,
}

impl SaveFile {
    /// Gives the game of `host` a store that writes to `out`.
    pub fn install(
        host: &Host,
        live: &Arc<LiveData>,
        base: &D2s,
        out: &Path,
        difficulty: u8,
    ) -> Result<Self> {
        std::fs::create_dir_all(out).with_context(|| format!("create {}", out.display()))?;
        let path = out.join(FILE);
        if path.exists() {
            std::fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
        let store = FileStore {
            path: path.clone(),
            base: base.clone(),
            tables: Arc::new(live.save.clone()),
            appearance: None,
            codec: crate::kit_mod::character_codec(),
        };
        host.server()
            .lock()
            .map_err(|_| anyhow!("server lock"))?
            .with(move |l| l.host_mut().game.set_storage(Box::new(store)))
            .map_err(|e| anyhow!("{e:?}"))?;
        Ok(Self {
            path,
            live: live.clone(),
            difficulty,
        })
    }

    /// What the file holds now; `null` before the first save.
    pub fn read(&self) -> Result<Value> {
        if !self.path.exists() {
            return Ok(Value::Null);
        }
        let bytes = std::fs::read(&self.path)?;
        let entry = read_header(&bytes, "saved", 0)
            .ok_or_else(|| anyhow!("character select refuses {}", self.path.display()))?;
        let save = crate::kit_mod::character_codec()
            .read(&self.live, &bytes, self.difficulty)
            .map_err(anyhow::Error::msg)?;
        let body = save.body.ok_or_else(|| anyhow!("the save has no body"))?;
        let words: Vec<u16> = body.quests.records[usize::from(self.difficulty)]
            .as_chunks()
            .0
            .iter()
            .map(|w| u16::from_le_bytes(*w))
            .collect();
        Ok(json!({
            "progression": entry.progression(),
            "difficulties": entry.difficulties_open(),
            "quests": words,
        }))
    }
}
