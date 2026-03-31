use std::collections::{HashMap, HashSet};

use causality_mcp_storage::Storage;
use causality_mcp_types::{
    CausalEvent, CausalityError, EventId, RootCauseCandidate, RootCauseResult, ServiceEdgeStats,
    ServiceGraphResult, TimestampNs, TraceResult,
};
use petgraph::algo::toposort;
use petgraph::graphmap::DiGraphMap;
use regex::Regex;

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub max_clock_skew_ms: i64,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_clock_skew_ms: 500,
        }
    }
}

pub struct CausalEngine {
    cfg: EngineConfig,
}

impl CausalEngine {
    pub fn new(cfg: EngineConfig) -> Self {
        Self { cfg }
    }

    pub fn trace_request(
        &self,
        storage: &Storage,
        trace_id: &str,
    ) -> Result<TraceResult, CausalityError> {
        let mut events = storage.get_trace_events(trace_id)?;
        if events.is_empty() {
            return Err(CausalityError::TraceNotFound {
                trace_id: trace_id.to_string(),
            });
        }

        self.assign_lamport_and_order(&mut events)?;
        Ok(TraceResult {
            trace_id: trace_id.to_string(),
            events,
        })
    }

    pub fn find_root_cause(
        &self,
        storage: &Storage,
        error_pattern: &str,
        window_secs: i64,
        max_candidates: usize,
    ) -> Result<RootCauseResult, CausalityError> {
        let re = Regex::new(error_pattern)
            .or_else(|_| Regex::new(&regex::escape(error_pattern)))
            .map_err(|e| CausalityError::Protocol(format!("invalid error_pattern: {e}")))?;

        let all = storage.iter_all_events()?;
        let mut matches: Vec<CausalEvent> = all
            .into_iter()
            .filter(|e| re.is_match(&e.message))
            .collect();

        matches.sort_by_key(|e| e.timestamp.0);
        let Some(first) = matches.first().cloned() else {
            return Ok(RootCauseResult { candidates: vec![] });
        };

        let window_end = TimestampNs(first.timestamp.0 + window_secs * 1_000_000_000);
        let in_window: Vec<CausalEvent> = matches
            .into_iter()
            .filter(|e| e.timestamp.0 <= window_end.0)
            .collect();

        let mut candidates = Vec::new();
        let mut seen = HashSet::new();
        for failure in in_window {
            let Some(trace_id) = failure.trace_id.clone() else {
                continue;
            };
            let mut trace = storage.get_trace_events(&trace_id)?;
            if trace.is_empty() {
                continue;
            }
            self.assign_lamport_and_order(&mut trace)?;
            let (root, path, hops) = self.root_for_failure(&trace, &failure.id)?;

            let key = format!(
                "{}:{}",
                root.service,
                root.message.chars().take(64).collect::<String>()
            );
            if !seen.insert(key) {
                continue;
            }

            let confidence = 1.0 / (1.0 + hops as f64);
            candidates.push(RootCauseCandidate {
                confidence,
                root,
                failure,
                path,
            });
        }

        candidates.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
        candidates.truncate(max_candidates);
        Ok(RootCauseResult { candidates })
    }

    pub fn correlate_services(
        &self,
        storage: &Storage,
        time_from: TimestampNs,
        time_to: TimestampNs,
        min_calls: u64,
    ) -> Result<ServiceGraphResult, CausalityError> {
        let events = storage.scan_time_range(time_from, time_to)?;

        let mut by_trace: HashMap<String, Vec<CausalEvent>> = HashMap::new();
        for e in events {
            if let Some(t) = &e.trace_id {
                by_trace.entry(t.to_string()).or_default().push(e);
            }
        }

        let mut edges: HashMap<(String, String), Vec<i64>> = HashMap::new();
        let mut edge_errors: HashMap<(String, String), u64> = HashMap::new();
        let mut edge_calls: HashMap<(String, String), u64> = HashMap::new();

        for (_, mut trace_events) in by_trace {
            trace_events.sort_by_key(|e| e.timestamp.0);
            for pair in trace_events.windows(2) {
                let a = &pair[0];
                let b = &pair[1];
                if a.service == b.service {
                    continue;
                }
                let dt_ms = (b.timestamp.0 - a.timestamp.0) as f64 / 1_000_000.0;
                if dt_ms.is_sign_negative() || dt_ms > (self.cfg.max_clock_skew_ms as f64 * 1000.0)
                {
                    continue;
                }

                let key = (a.service.to_string(), b.service.to_string());
                edge_calls
                    .entry(key.clone())
                    .and_modify(|c| *c += 1)
                    .or_insert(1);
                edges
                    .entry(key.clone())
                    .or_default()
                    .push(dt_ms.round() as i64);
                if b.level == causality_mcp_types::Level::Error {
                    edge_errors.entry(key).and_modify(|c| *c += 1).or_insert(1);
                }
            }
        }

        let mut out = Vec::new();
        for ((from, to), calls) in edge_calls {
            if calls < min_calls {
                continue;
            }
            let mut lats = edges
                .remove(&(from.clone(), to.clone()))
                .unwrap_or_default();
            lats.sort();
            let mean = if lats.is_empty() {
                0.0
            } else {
                lats.iter().sum::<i64>() as f64 / lats.len() as f64
            };
            let p99 = if lats.is_empty() {
                0.0
            } else {
                let idx = ((lats.len() as f64) * 0.99).ceil() as usize;
                lats[usize::min(idx.saturating_sub(1), lats.len() - 1)] as f64
            };
            let errs = edge_errors
                .get(&(from.clone(), to.clone()))
                .copied()
                .unwrap_or(0);
            let error_rate = errs as f64 / calls as f64;
            out.push(ServiceEdgeStats {
                from,
                to,
                calls,
                mean_latency_ms: mean,
                p99_latency_ms: p99,
                error_rate,
            });
        }

        out.sort_by(|a, b| b.calls.cmp(&a.calls));
        Ok(ServiceGraphResult { edges: out })
    }

    pub fn export_timeline(
        &self,
        storage: &Storage,
        trace_id: &str,
        format: &str,
    ) -> Result<String, CausalityError> {
        let trace = self.trace_request(storage, trace_id)?;
        match format {
            "markdown" => Ok(render_markdown(&trace.events)),
            "csv" => Ok(render_csv(&trace.events)),
            "html" => Ok(render_html(&trace.events)),
            other => Err(CausalityError::Protocol(format!(
                "unsupported export format: {other}"
            ))),
        }
    }

    fn assign_lamport_and_order(&self, events: &mut [CausalEvent]) -> Result<(), CausalityError> {
        events.sort_by_key(|e| (e.timestamp.0, e.id));

        let mut graph = DiGraphMap::<EventId, ()>::new();
        for e in events.iter() {
            graph.add_node(e.id);
        }

        for pair in events.windows(2) {
            let a = &pair[0];
            let b = &pair[1];
            let dt_ms = (b.timestamp.0 - a.timestamp.0) / 1_000_000;
            if dt_ms >= 0 && dt_ms <= self.cfg.max_clock_skew_ms {
                graph.add_edge(a.id, b.id, ());
            }
        }

        let by_id: HashMap<EventId, usize> =
            events.iter().enumerate().map(|(i, e)| (e.id, i)).collect();

        for e in events.iter() {
            if let Some(parent) = &e.parent_id {
                graph.add_edge(*parent, e.id, ());
            }
        }

        let order = toposort(&graph, None).map_err(|_| CausalityError::CyclicCausality)?;

        let mut lamport: HashMap<EventId, u64> = HashMap::new();
        for node in order {
            let mut max_parent = 0u64;
            for parent in graph.neighbors_directed(node, petgraph::Direction::Incoming) {
                max_parent = max_parent.max(*lamport.get(&parent).unwrap_or(&0));
            }
            lamport.insert(node, max_parent + 1);
        }

        for (id, idx) in by_id {
            if let Some(v) = lamport.get(&id) {
                events[idx].lamport = *v;
            }
        }

        events.sort_by_key(|e| (e.lamport, e.timestamp.0, e.id));
        Ok(())
    }

    fn root_for_failure(
        &self,
        trace: &[CausalEvent],
        failure_id: &EventId,
    ) -> Result<(CausalEvent, Vec<CausalEvent>, usize), CausalityError> {
        let mut graph = DiGraphMap::<EventId, ()>::new();
        let mut by_id: HashMap<EventId, CausalEvent> = HashMap::new();
        for e in trace.iter() {
            graph.add_node(e.id);
            by_id.insert(e.id, e.clone());
        }

        for pair in trace.windows(2) {
            graph.add_edge(pair[0].id, pair[1].id, ());
        }

        for e in trace.iter() {
            if let Some(parent) = &e.parent_id {
                graph.add_edge(*parent, e.id, ());
            }
        }

        let mut current = *failure_id;
        let mut path = vec![by_id
            .get(&current)
            .cloned()
            .ok_or_else(|| CausalityError::Protocol("failure event not in trace".into()))?];

        let mut hops = 0usize;
        loop {
            let mut incoming: Vec<EventId> = graph
                .neighbors_directed(current, petgraph::Direction::Incoming)
                .collect();
            if incoming.is_empty() {
                break;
            }
            incoming.sort();
            let next = incoming[0];
            current = next;
            path.push(
                by_id
                    .get(&current)
                    .cloned()
                    .ok_or_else(|| CausalityError::Protocol("broken trace graph".into()))?,
            );
            hops += 1;
            if hops > trace.len() {
                return Err(CausalityError::CyclicCausality);
            }
        }

        path.reverse();
        let root = path
            .first()
            .cloned()
            .ok_or_else(|| CausalityError::Protocol("root cause path unexpectedly empty".into()))?;

        Ok((root, path, hops))
    }
}

fn render_markdown(events: &[CausalEvent]) -> String {
    let mut out = String::new();
    out.push_str("| lamport | timestamp | service | level | message |\n");
    out.push_str("|---:|---|---|---|---|\n");
    for e in events {
        let ts = e.timestamp.to_utc().to_rfc3339();
        out.push_str(&format!(
            "| {} | {} | {} | {:?} | {} |\n",
            e.lamport,
            ts,
            e.service,
            e.level,
            e.message.replace('\n', " ")
        ));
    }
    out
}

fn render_csv(events: &[CausalEvent]) -> String {
    let mut out = String::new();
    out.push_str("lamport,timestamp,service,level,message\n");
    for e in events {
        let ts = e.timestamp.to_utc().to_rfc3339();
        let msg = e.message.replace('"', "\"\"").replace('\n', " ");
        out.push_str(&format!(
            "{},{},{},{:?},\"{}\"\n",
            e.lamport, ts, e.service, e.level, msg
        ));
    }
    out
}

fn render_html(events: &[CausalEvent]) -> String {
    let mut rows = String::new();
    for e in events {
        let ts = e.timestamp.to_utc().to_rfc3339();
        rows.push_str(&format!(
            "<tr><td class=\"num\">{}</td><td>{}</td><td>{}</td><td>{:?}</td><td>{}</td></tr>\n",
            e.lamport,
            escape_html(&ts),
            escape_html(&e.service),
            e.level,
            escape_html(&e.message)
        ));
    }
    let mut js_data = String::new();
    js_data.push('[');
    for (i, e) in events.iter().enumerate() {
        let ts = e.timestamp.to_utc().to_rfc3339();
        if i > 0 {
            js_data.push(',');
        }
        js_data.push_str(&format!(
            "{{\"lamport\":{},\"ts\":\"{}\",\"service\":\"{}\",\"level\":\"{:?}\"}}",
            e.lamport,
            escape_js(&ts),
            escape_js(&e.service),
            e.level
        ));
    }
    js_data.push(']');
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"/><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/><title>Trace Timeline</title><style>body{{{{font-family:system-ui,-apple-system,Segoe UI,Roboto,Arial,sans-serif;margin:16px}}}}table{{{{border-collapse:collapse;width:100%}}}}th,td{{{{border:1px solid #ddd;padding:8px}}}}th{{{{background:#f6f6f6;text-align:left}}}}td.num{{{{text-align:right}}}}.chart{{{{display:flex;gap:8px;align-items:flex-end;height:160px;margin:12px 0;border-bottom:1px solid #ddd}}}}.bar{{{{background:#4f46e5;width:20px}}}}.legend{{{{display:flex;gap:12px;flex-wrap:wrap;margin:8px 0 16px 0;font-size:12px}}}}</style></head><body><h1>Trace Timeline</h1><div class=\"legend\"></div><div class=\"chart\"></div><table><thead><tr><th>Lamport</th><th>Timestamp</th><th>Service</th><th>Level</th><th>Message</th></tr></thead><tbody>{}</tbody></table><script>function aggByService(ev){{{{const m=new Map();for(const e of ev){{{{const k=e.service;const cur=m.get(k)||{{{{count:0,err:0}}}};cur.count++;if(String(e.level).toLowerCase()==='error')cur.err++;m.set(k,cur)}}}}return Array.from(m,([k,v])=>{{{{return {{{{service:k,count:v.count,err:v.err}}}}}}}})}}}}function renderBars(agg){{{{const max=Math.max(1,...agg.map(function(a){{{{return a.count}}}})));const chart=document.querySelector('.chart');chart.innerHTML='';for(const a of agg){{{{const h=Math.round((a.count/max)*150)+10;const div=document.createElement('div');div.className='bar';div.style.height=h+'px';div.title=a.service+': '+a.count+' events, '+a.err+' errors';chart.appendChild(div)}}}}const legend=document.querySelector('.legend');legend.innerHTML=agg.map(function(a){{{{return '<span><strong>'+a.service.replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;')+'</strong>: '+a.count+' ev, '+a.err+' err</span>'}}}}).join(' ')}}}}const data = {};\nconst agg=aggByService(data);renderBars(agg);</script></body></html>",
        rows,
        js_data
    )
}

fn escape_html(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            '\'' => "&#39;".into(),
            _ => c.to_string(),
        })
        .collect::<String>()
}

fn escape_js(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\\' => "\\\\".into(),
            '"' => "\\\"".into(),
            '\'' => "\\'".into(),
            '\n' => "\\n".into(),
            '\r' => "\\r".into(),
            '\t' => "\\t".into(),
            _ => c.to_string(),
        })
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use causality_mcp_types::Level;

    #[test]
    fn lamport_increases_in_time_order() {
        let engine = CausalEngine::new(EngineConfig {
            max_clock_skew_ms: 500,
        });
        let mut events = vec![
            CausalEvent {
                id: EventId::hash_bytes(&[b"a"]),
                timestamp: TimestampNs(1),
                lamport: 0,
                service: "a".to_string(),
                trace_id: Some("t".to_string()),
                level: Level::Info,
                message: "a".to_string(),
                parent_id: None,
                fields: vec![],
            },
            CausalEvent {
                id: EventId::hash_bytes(&[b"b"]),
                timestamp: TimestampNs(2),
                lamport: 0,
                service: "b".to_string(),
                trace_id: Some("t".to_string()),
                level: Level::Info,
                message: "b".to_string(),
                parent_id: None,
                fields: vec![],
            },
        ];

        engine.assign_lamport_and_order(&mut events).unwrap();
        assert!(events[0].lamport < events[1].lamport);
    }
}
