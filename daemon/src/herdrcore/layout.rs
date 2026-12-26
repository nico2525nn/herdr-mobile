//! Workspaces and tabs on Core: labels on terminals, since Core has neither.

use super::*;

pub(super) const SPACE_ORDER_LABEL: &str = "herdr.space_order";
pub(super) const TAB_ORDER_LABEL: &str = "herdr.tab_order";

impl CoreClient {
    pub async fn create_workspace(&self, label: Option<&str>, cwd: Option<&str>) -> Result<String> {
        let space_id = format!("core-space-{:016x}", rand::random::<u64>());
        let tab_id = format!("core-tab-{:016x}", rand::random::<u64>());
        let label = label.filter(|value| !value.trim().is_empty()).unwrap_or("Workspace");
        let labels = json!({
            "herdr.space":space_id,
            "herdr.space_label":label,
            "herdr.tab":tab_id,
            "herdr.tab_label":"1",
            "where":format!("{label} / 1"),
        });
        self.run_shell(cwd, labels).await?;
        Ok(space_id)
    }

    pub async fn create_tab(&self, workspace_id: &str, label: Option<&str>) -> Result<String> {
        let core = self.snapshot().await?;
        let snapshot = translate_snapshot(
            core.seq, &core.terminals, core.version, None,
            &std::collections::HashMap::new(),
        );
        let workspace = snapshot.workspaces.iter().find(|workspace| workspace.id == workspace_id)
            .ok_or_else(|| anyhow!("not_found: workspace {workspace_id}"))?;
        let workspace_label = workspace.label.clone();
        let cwd = workspace.path.clone();
        let tab_id = format!("core-tab-{:016x}", rand::random::<u64>());
        let tab_label = label.filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| (workspace.tabs.iter().map(|tab| tab.number).max().unwrap_or(0) + 1)
                .to_string());
        let labels = json!({
            "herdr.space":workspace_id,
            "herdr.space_label":workspace_label,
            "herdr.tab":tab_id,
            "herdr.tab_label":tab_label,
            "where":format!("{} / {}", workspace.label, tab_label),
        });
        self.run_shell(cwd.as_deref(), labels).await?;
        Ok(tab_id)
    }

    /// Write one order label per terminal, restoring already-applied labels
    /// if a later RPC fails. Core has no batch label RPC, so a mid-sequence
    /// failure used to leave a half-reordered session even though the caller
    /// received an error.
    pub(super) async fn apply_order_labels(
        &self,
        key: &str,
        updates: &[(String, Option<String>, i64)],
    ) -> Result<()> {
        for update in updates {
            let mut labels = serde_json::Map::new();
            labels.insert(key.to_owned(), Value::String(update.2.to_string()));
            if let Err(error) = self.label(&update.0, Value::Object(labels)).await {
                // A failed response does not prove the write did not land
                // (timeout/lost reply). Restore EVERY target, not only RPCs
                // that answered Ok, so an uncertain last write is covered too.
                for done in updates.iter().rev() {
                    let mut labels = serde_json::Map::new();
                    labels.insert(
                        key.to_owned(),
                        Value::String(done.1.clone().unwrap_or_default()),
                    );
                    if let Err(restore_error) =
                        self.label(&done.0, Value::Object(labels)).await
                    {
                        tracing::warn!(
                            "cannot restore {key} label on {}: {restore_error:#}",
                            done.0
                        );
                    }
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// Reorder spaces by writing an order label on every terminal in each
    /// space. Core has no native ordering method; labels are the durable,
    /// restart-safe source `translate_snapshot` sorts by.
    pub async fn move_workspace(&self, workspace_id: &str, insert_index: i64) -> Result<()> {
        let _guard = self.reorder_lock.lock().await;
        let terminals = self.list(false).await?;
        let mut order = ordered_workspace_ids(&terminals);
        let Some(from) = order.iter().position(|id| id == workspace_id) else {
            bail!("not_found: workspace {workspace_id}");
        };
        let item = order.remove(from);
        // The wire index counts the list WITH the item still in it (the
        // Kotlin Reorder.insertIndex contract). After remove() the target is
        // one slot lower for a downward move.
        let to = adjusted_insert_index(from, insert_index)
            .clamp(0, order.len() as i64) as usize;
        order.insert(to, item);
        let mut updates = Vec::new();
        for (index, id) in order.iter().enumerate() {
            for terminal in terminals.iter().filter(|t| workspace_id_of(t).as_deref() == Some(id)) {
                let Some(address) = field_string(terminal, "address") else { continue };
                let labels = terminal.get("labels").unwrap_or(&Value::Null);
                let old = labels.get(SPACE_ORDER_LABEL).and_then(|value| {
                    value.as_str().map(str::to_owned)
                        .or_else(|| value.as_i64().map(|number| number.to_string()))
                });
                updates.push((address.to_owned(), old, index as i64));
            }
        }
        self.apply_order_labels(SPACE_ORDER_LABEL, &updates).await
    }

    /// Reorder tabs inside one workspace using the same label mechanism.
    pub async fn move_tab(&self, tab_id: &str, insert_index: i64) -> Result<()> {
        let _guard = self.reorder_lock.lock().await;
        let terminals = self.list(false).await?;
        let workspace = terminals
            .iter()
            .find(|t| tab_id_of(t).as_deref() == Some(tab_id))
            .and_then(workspace_id_of)
            .context("tab has no workspace label")?;
        let scoped: Vec<Value> = terminals
            .iter()
            .filter(|t| workspace_id_of(t).as_deref() == Some(workspace.as_str()))
            .cloned()
            .collect();
        let mut order = ordered_tab_ids(&scoped);
        let Some(from) = order.iter().position(|id| id == tab_id) else {
            bail!("not_found: tab {tab_id}");
        };
        let item = order.remove(from);
        let to = adjusted_insert_index(from, insert_index)
            .clamp(0, order.len() as i64) as usize;
        order.insert(to, item);
        let mut updates = Vec::new();
        for (index, id) in order.iter().enumerate() {
            for terminal in scoped.iter().filter(|t| tab_id_of(t).as_deref() == Some(id)) {
                let Some(address) = field_string(terminal, "address") else { continue };
                let labels = terminal.get("labels").unwrap_or(&Value::Null);
                let old = labels.get(TAB_ORDER_LABEL).and_then(|value| {
                    value.as_str().map(str::to_owned)
                        .or_else(|| value.as_i64().map(|number| number.to_string()))
                });
                updates.push((address.to_owned(), old, index as i64));
            }
        }
        self.apply_order_labels(TAB_ORDER_LABEL, &updates).await
    }

    pub async fn close_tab(&self, tab_id: &str) -> Result<()> {
        let terminals = self.list(true).await?;
        let selected = terminals.into_iter().filter(|terminal| {
            tab_id_of(terminal).as_deref() == Some(tab_id)
        }).collect::<Vec<_>>();
        // Idempotent: a second tap after a concurrent tab.closed is a success,
        // not a 404 the app surfaces as a failure.
        self.close_selected(selected.into_iter()).await
    }

    pub async fn close_workspace(&self, workspace_id: &str) -> Result<()> {
        let terminals = self.list(true).await?;
        let selected = terminals.iter().filter(|terminal| {
            workspace_id_of(terminal).as_deref() == Some(workspace_id)
        }).cloned().collect::<Vec<_>>();
        // Idempotent like close_tab: a concurrent/duplicate close is success.
        self.close_selected(selected.into_iter()).await
    }

    pub(super) async fn close_selected(&self, terminals: impl Iterator<Item = Value>) -> Result<()> {
        let mut first_error: Option<anyhow::Error> = None;
        for terminal in terminals {
            let Some(address) = field_string(&terminal, "address") else { continue };
            let state = field_string(&terminal, "state").unwrap_or("unknown");
            let mut finished = state == "finished";
            if state == "live" {
                let result = self.call("terminal.kill", json!({"terminal":address})).await?;
                finished = field_string(&result, "state") == Some("finished");
            }
            if finished {
                match self.call("terminal.rm", json!({"terminal":address})).await {
                    Ok(_) => {}
                    Err(error) if format!("{error:#}").contains("not_found") => {}
                    Err(error) if format!("{error:#}").contains("live") => {
                        if first_error.is_none() {
                            first_error = Some(anyhow!("failed: terminal {address} is live"));
                        }
                    }
                    Err(error) => {
                        if first_error.is_none() { first_error = Some(error); }
                    }
                }
            } else if first_error.is_none() {
                first_error = Some(anyhow!("failed: terminal {address} is {state}"));
            }
        }
        // A multi-pane tab may close most of its panes, but a leftover live
        // terminal is a partial failure: the caller must not move away as if
        // the whole tab/workspace closed.
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub async fn rename_tab(&self, tab_id: &str, label: &str) -> Result<()> {
        let terminals = self.list(false).await?;
        let matched: Vec<_> = terminals.into_iter().filter(|terminal| {
            tab_id_of(terminal).as_deref() == Some(tab_id)
        }).collect();
        if matched.is_empty() { bail!("not_found: tab {tab_id}"); }
        for terminal in matched {
            let address = field_string(&terminal, "address").unwrap_or_default();
            let labels = terminal.get("labels").unwrap_or(&Value::Null);
            let (old_space, _old_tab) = split_where(field_string(labels, "where"));
            let space = field_string(labels, "herdr.space_label").map(str::to_owned).or(old_space).unwrap_or_else(|| "Herdr core".to_owned());
            let mut updates = json!({"herdr.tab_label":label,"where":format!("{space} / {label}")});
            // Freeze where-derived ids before changing `where`, or a rename
            // would move the same pane to a different route.
            if let Some(id) = workspace_id_of(&terminal) { updates["herdr.space"] = Value::String(id); }
            if let Some(id) = tab_id_of(&terminal) { updates["herdr.tab"] = Value::String(id); }
            self.label(address, updates.take()).await?;
        }
        Ok(())
    }

    pub async fn rename_workspace(&self, workspace_id: &str, label: &str) -> Result<()> {
        let terminals = self.list(false).await?;
        let matched: Vec<_> = terminals.into_iter().filter(|terminal| {
            workspace_id_of(terminal).as_deref() == Some(workspace_id)
        }).collect();
        if matched.is_empty() { bail!("not_found: workspace {workspace_id}"); }
        for terminal in matched {
            let address = field_string(&terminal, "address").unwrap_or_default();
            let labels = terminal.get("labels").unwrap_or(&Value::Null);
            let (_, old_tab) = split_where(field_string(labels, "where"));
            let tab = field_string(labels, "herdr.tab_label").map(str::to_owned).or(old_tab).unwrap_or_else(|| "1".to_owned());
            let mut updates = json!({"herdr.space_label":label,"where":format!("{label} / {tab}")});
            if let Some(id) = workspace_id_of(&terminal) { updates["herdr.space"] = Value::String(id); }
            if let Some(id) = tab_id_of(&terminal) { updates["herdr.tab"] = Value::String(id); }
            self.label(address, updates.take()).await?;
        }
        Ok(())
    }
}

pub(super) fn adjusted_insert_index(from: usize, insert_index: i64) -> i64 {
    if (from as i64) < insert_index {
        insert_index - 1
    } else {
        insert_index
    }
}

pub(super) fn order_label(labels: &Value, key: &str) -> i64 {
    labels.get(key)
        .and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()))
        .unwrap_or(i64::MAX)
}

fn aggregate_order(
    terminals: &[Value],
    id_of: impl Fn(&Value) -> Option<String>,
    order_key: &str,
) -> HashMap<String, i64> {
    let mut orders: HashMap<String, i64> = HashMap::new();
    for terminal in terminals {
        let Some(id) = id_of(terminal) else { continue };
        let labels = terminal.get("labels").unwrap_or(&Value::Null);
        let order = order_label(labels, order_key);
        orders
            .entry(id)
            .and_modify(|current| *current = (*current).min(order))
            .or_insert(order);
    }
    orders
}

fn ordered_tab_ids(terminals: &[Value]) -> Vec<String> {
    let tab_orders = aggregate_order(terminals, tab_id_of, TAB_ORDER_LABEL);
    let mut seen: HashMap<String, (i64, usize)> = HashMap::new();
    for (index, terminal) in terminals.iter().enumerate() {
        let Some(id) = tab_id_of(terminal) else { continue };
        let order = tab_orders.get(&id).copied().unwrap_or(i64::MAX);
        let key = (order, index);
        seen.entry(id)
            .and_modify(|current| {
                if key < *current {
                    *current = key;
                }
            })
            .or_insert(key);
    }
    let mut ids: Vec<(String, (i64, usize))> = seen.into_iter().collect();
    ids.sort_by_key(|(_, key)| *key);
    ids.into_iter().map(|(id, _)| id).collect()
}

/// Workspaces sort by `(space_order, min tab_order, first terminal index)` in
/// `translate_snapshot`. Reordering must use the exact same key: sorting only
/// by `(space_order, index)` desynchronized the saved order from the rendered
/// order whenever two spaces had equal space labels.
pub(super) fn ordered_workspace_ids(terminals: &[Value]) -> Vec<String> {
    // translate_snapshot aggregates space_order per workspace and tab_order
    // per tab, then sorts terminals. Reusing raw per-terminal labels here
    // picked a different terminal when a group had mixed order labels.
    let spaces = aggregate_order(terminals, workspace_id_of, SPACE_ORDER_LABEL);
    let tabs = aggregate_order(terminals, tab_id_of, TAB_ORDER_LABEL);
    let mut seen: HashMap<String, (i64, i64, usize)> = HashMap::new();
    for (index, terminal) in terminals.iter().enumerate() {
        let Some(id) = workspace_id_of(terminal) else { continue };
        let space = spaces.get(&id).copied().unwrap_or(i64::MAX);
        let tab = tab_id_of(terminal)
            .and_then(|tab| tabs.get(&tab).copied())
            .unwrap_or(i64::MAX);
        let key = (space, tab, index);
        seen.entry(id)
            .and_modify(|current| {
                if key < *current {
                    *current = key;
                }
            })
            .or_insert(key);
    }
    let mut ids: Vec<(String, (i64, i64, usize))> = seen.into_iter().collect();
    ids.sort_by_key(|(_, key)| *key);
    ids.into_iter().map(|(id, _)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_reorder_uses_the_snapshot_tie_breaker() {
        // Equal space_order is resolved by the minimum tab_order in both the
        // rendered snapshot and the move source list. Raw enumeration order
        // (A before B) must not win here.
        let terminals = vec![
            json!({"address":"a1","labels":{"herdr.space":"A","herdr.space_order":0,"herdr.tab":"a1","herdr.tab_order":5}}),
            json!({"address":"b1","labels":{"herdr.space":"B","herdr.space_order":0,"herdr.tab":"b1","herdr.tab_order":0}}),
            // A's winning tab_order is on a later terminal; the snapshot
            // tie-breaks by that terminal's index, not A's first index.
            json!({"address":"a2","labels":{"herdr.space":"A","herdr.space_order":0,"herdr.tab":"a2","herdr.tab_order":0}}),
        ];
        let snapshot = translate_snapshot(1, &terminals, None, None, &std::collections::HashMap::new());
        let rendered: Vec<_> = snapshot.workspaces.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(rendered, ["B", "A"]);
        assert_eq!(ordered_workspace_ids(&terminals), ["B", "A"]);
    }

    #[test]
    fn reorder_uses_snapshot_aggregated_group_keys() {
        // A's winning space_order and tab_order live on different terminals.
        // The snapshot aggregates each key per group; a per-terminal minimum
        // tuple picks A's (0,5,2) instead of the rendered (0,0,0).
        let terminals = vec![
            json!({"address":"a1","labels":{"herdr.space":"A","herdr.space_order":5,"herdr.tab":"a1","herdr.tab_order":0}}),
            json!({"address":"b1","labels":{"herdr.space":"B","herdr.space_order":0,"herdr.tab":"b1","herdr.tab_order":0}}),
            json!({"address":"a2","labels":{"herdr.space":"A","herdr.space_order":0,"herdr.tab":"a2","herdr.tab_order":5}}),
        ];
        let snapshot = translate_snapshot(1, &terminals, None, None, &std::collections::HashMap::new());
        let rendered: Vec<_> = snapshot.workspaces.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(rendered, ["A", "B"]);
        assert_eq!(ordered_workspace_ids(&terminals), ["A", "B"]);
    }

    #[test]
    fn reorder_adjusts_for_the_removed_item() {
        assert_eq!(adjusted_insert_index(0, 2), 1); // A to middle -> [B,A,C]
        assert_eq!(adjusted_insert_index(0, 1), 0); // already there
        assert_eq!(adjusted_insert_index(2, 0), 0); // upward
        assert_eq!(adjusted_insert_index(0, 3), 2); // to end
    }
}
