//! Commands: favourites / history.

use super::*;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FavCmd {
    AddGroup {
        name: String,
    },
    RenameGroup {
        id: u64,
        name: String,
    },
    DeleteGroup {
        id: u64,
    },
    MoveGroup {
        id: u64,
        delta: i32,
    },
    Collapse {
        id: u64,
        collapsed: bool,
    },
    AddItem {
        id: u64,
        path: String,
        index: Option<usize>,
    },
    RemoveItem {
        id: u64,
        index: usize,
    },
    Alias {
        id: u64,
        index: usize,
        alias: Option<String>,
    },
    MoveItem {
        from_group: u64,
        from_index: usize,
        to_group: u64,
        to_index: usize,
    },
    RestoreDefault,
}

#[tauri::command]
pub fn favorites_get(state: State<'_, AppState>) -> Favorites {
    state.favorites.locked().clone()
}

#[tauri::command]
pub async fn favorites_cmd(app: AppHandle, cmd: FavCmd) -> R<Favorites> {
    off_main(app, move |state| {
        let _gate = store_gate();
        let snap = {
            let mut f = state.favorites.locked();
            match cmd {
                FavCmd::AddGroup { name } => {
                    f.add_group(&name);
                }
                FavCmd::RenameGroup { id, name } => f.rename_group(id, &name),
                FavCmd::DeleteGroup { id } => f.delete_group(id),
                FavCmd::MoveGroup { id, delta } => f.move_group(id, delta),
                FavCmd::Collapse { id, collapsed } => f.set_collapsed(id, collapsed),
                FavCmd::AddItem { id, path, index } => {
                    f.add_item(id, &path, index);
                }
                FavCmd::RemoveItem { id, index } => f.remove_item(id, index),
                FavCmd::Alias { id, index, alias } => f.set_alias(id, index, alias),
                FavCmd::MoveItem {
                    from_group,
                    from_index,
                    to_group,
                    to_index,
                } => f.move_item(from_group, from_index, to_group, to_index),
                FavCmd::RestoreDefault => {
                    f.restore_default_group();
                }
            }
            f.clone()
        };
        state.save_favorites();
        Ok(snap)
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MarkCmd {
    Set {
        key: String,
        path: String,
        item: Option<String>,
    },
    Remove {
        key: String,
    },
}

#[tauri::command]
pub fn marks_get(state: State<'_, AppState>) -> Marks {
    state.marks.locked().clone()
}

/// Changes the vim folder marks and saves them; on an error nothing changes.
#[tauri::command]
pub async fn marks_cmd(app: AppHandle, cmd: MarkCmd) -> R<Marks> {
    off_main(app, move |state| {
        let _gate = store_gate();
        let mut next = state.marks.locked().clone();
        match cmd {
            MarkCmd::Set { key, path, item } => {
                if !next.set(&key, &path, item) {
                    return Err(format!("Not a mark key: {key}"));
                }
            }
            MarkCmd::Remove { key } => {
                next.remove(&key);
            }
        }
        state.save_marks(&next).map_err(e)?;
        *state.marks.locked() = next.clone();
        Ok(next)
    })
    .await
}

/// The history, newest first, without folders that were deleted or renamed since
/// (dropped from the store too); folders on a drive that is not connected stay.
#[tauri::command]
pub async fn history_get(state: State<'_, AppState>) -> R<Vec<String>> {
    let n = state.settings.read_locked().history_count;
    let list = state.db.history(n).map_err(e)?;
    let gone: Vec<String> = tauri::async_runtime::spawn_blocking({
        let list = list.clone();
        move || {
            list.into_iter()
                .filter(|p| drives::folder_gone(Path::new(p)))
                .collect()
        }
    })
    .await
    .map_err(e)?;
    for p in &gone {
        state.db.remove_history(Some(p)).map_err(e)?;
    }
    Ok(list.into_iter().filter(|p| !gone.contains(p)).collect())
}

#[tauri::command]
pub fn history_remove(state: State<'_, AppState>, path: Option<String>) -> R<()> {
    state.db.remove_history(path.as_deref()).map_err(e)
}
