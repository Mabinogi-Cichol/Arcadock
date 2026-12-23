use super::*;

pub async fn inspect_scrape(
    data_dir: &Path,
    library: &LibraryConfig,
    limit: usize,
    online: bool,
) -> io::Result<Value> {
    let start = std::time::Instant::now();
    let preview = preview_library_scan(&library.paths, &library.scan, limit);
    let mut providers = Vec::new();
    let mut load_errors = Vec::new();
    if online && !preview.items.is_empty() {
        // Plugin settings are persisted in SQLite. Inspection uses manifest defaults.
        let registry = ScraperManager::load_registry(
            data_dir,
            PluginSettings::default(),
            Some(&library.scraper.providers),
        )
        .await?;
        for id in &library.scraper.providers {
            let invocation = registry.plugin(id).and_then(|plugin| {
                let (runtime, ctx) = plugin.invocation(
                    &registry.settings,
                    &library.scraper,
                    BTreeMap::new(),
                    true,
                )?;
                Ok((runtime, ctx, plugin.manifest.clone()))
            });
            providers.push((id, invocation));
        }
        load_errors = registry.errors;
    }
    let mut counts = BTreeMap::from([
        ("planned", 0),
        ("skipped_invalid", 0),
        ("matched", 0),
        ("unmatched", 0),
        ("rejected", 0),
        ("error", 0),
    ]);
    let mut items = Vec::new();
    for item in preview.items {
        let queries = build_search_queries(&item.folder_name);
        let mut candidates = Vec::new();
        let mut matched = None;
        let mut errors = Vec::new();
        let (status, reason) = if queries.is_empty() {
            ("skipped_invalid", Some("invalid_query"))
        } else if !online {
            ("planned", None)
        } else {
            for (id, invocation) in &providers {
                match invocation {
                    Ok((runtime, ctx, manifest)) => {
                        match search_best(
                            id,
                            runtime,
                            ctx,
                            &manifest.match_queries(&queries),
                            &item.category_path,
                            &mut candidates,
                        )
                        .await
                        {
                            Ok(found) => matched = matched.or(found),
                            Err(error) => errors.push(error),
                        }
                    }
                    Err(error) => errors.push(format!("{id} search setup: {error}")),
                }
            }
            if matched.is_some() {
                ("matched", None)
            } else if !errors.is_empty() {
                ("error", Some("provider_error"))
            } else if let Some(candidate) =
                candidates.iter().max_by(|a, b| a.score.total_cmp(&b.score))
            {
                ("rejected", candidate.rejection)
            } else if providers.is_empty() {
                ("unmatched", Some("no_providers"))
            } else {
                ("unmatched", Some("no_candidates"))
            }
        };
        *counts.get_mut(status).expect("known inspect status") += 1;
        items.push(serde_json::json!({
            "folder_name": item.folder_name,
            "category_path": item.category_path,
            "queries": queries,
            "status": status,
            "reason": reason,
            "match": matched.map(|index| &candidates[index]),
            "candidates": candidates,
            "errors": errors,
        }));
    }
    Ok(serde_json::json!({
        "library": library.id,
        "online": online,
        "use_standard_package_layout": library.scan.use_standard_package_layout,
        "providers": library.scraper.providers,
        "total": preview.total_games,
        "processed": items.len(),
        "truncated": preview.truncated,
        "duration_ms": start.elapsed().as_millis(),
        "counts": counts,
        "items": items,
        "scan_errors": preview.errors,
        "plugin_load_errors": load_errors,
    }))
}
