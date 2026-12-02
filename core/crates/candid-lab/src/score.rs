//! `score`: grade a run of the standard day against its answer key, as one fixed scorecard.
//!
//! The answer key (`truth.json`) is written once from the day's raw records and lives with the pack, outside the
//! repository. The card has the same rows every time so versions can be compared: messages, people, items,
//! activity, questions (listed, not graded yet) and cost. Matching is deliberately simple and lenient (character
//! bigram overlap, keyword hits): the card is for trends between versions, not for exact accounting.

use crate::diff::title_key;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

/// Letters, digits and CJK only, lowercased.
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Dice overlap of character bigrams on normalised text; short strings must be equal.
fn similar(a: &str, b: &str) -> f64 {
    let (a, b) = (norm(a), norm(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a.chars().count() < 3 || b.chars().count() < 3 {
        return if a == b { 1.0 } else { 0.0 };
    }
    let grams = |s: &str| {
        let c: Vec<char> = s.chars().collect();
        c.windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>()
    };
    let (ga, gb) = (grams(&a), grams(&b));
    let mut pool: BTreeMap<(char, char), i32> = BTreeMap::new();
    for g in &gb {
        *pool.entry(*g).or_default() += 1;
    }
    let mut common = 0;
    for g in &ga {
        if let Some(n) = pool.get_mut(g) {
            if *n > 0 {
                *n -= 1;
                common += 1;
            }
        }
    }
    2.0 * common as f64 / (ga.len() + gb.len()) as f64
}

/// Minutes since midnight from "HH:MM" or the dump's "MM-DD HH:MM:SS".
fn minutes(s: &str) -> Option<i64> {
    let hm = s.rsplit(' ').next()?;
    let mut p = hm.split(':');
    Some(p.next()?.parse::<i64>().ok()? * 60 + p.next()?.parse::<i64>().ok()?)
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn is_media(text: &str) -> bool {
    let t = text.trim();
    (t.starts_with('[') || t.starts_with('［')) && t.chars().count() <= 8 || norm(t).is_empty()
}

fn pct(n: usize, d: usize) -> String {
    if d == 0 { "—".into() } else { format!("{}%", (n * 100 + d / 2) / d) }
}

fn messages(truth: &Value, dump: &Value, day: &str) -> Value {
    let (mut total, mut found, mut side_ok, mut timed, mut late, mut extra, mut dup, mut split) = (0, 0, 0, 0, 0, 0, 0, 0);
    let mut missing_by_conv = vec![];
    for tc in truth["conversations"].as_array().into_iter().flatten() {
        let key = title_key(s(&tc["title"]));
        let runs: Vec<&Value> = dump["conversations"].as_array().into_iter().flatten()
            .filter(|c| c["kind"] == "chat" && s(&c["app"]) == s(&tc["app"]) && similar(&title_key(s(&c["title"])), &key) >= 0.7)
            .collect();
        if runs.len() > 1 {
            split += runs.len() - 1;
        }
        let run_msgs: Vec<&Value> = runs.iter().flat_map(|c| c["messages"].as_array().into_iter().flatten())
            .filter(|m| s(&m["t"]).starts_with(day) && !is_media(s(&m["text"])))
            .collect();
        let mut used = vec![false; run_msgs.len()];
        let truth_msgs = tc["messages"].as_array().cloned().unwrap_or_default();
        let mut missing = 0;
        for tm in &truth_msgs {
            total += 1;
            let best = run_msgs.iter().enumerate().filter(|(i, _)| !used[*i])
                .map(|(i, m)| (i, similar(s(&tm["text"]), s(&m["text"]))))
                .filter(|(_, x)| *x >= 0.6)
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let Some((i, _)) = best else {
                missing += 1;
                continue;
            };
            used[i] = true;
            found += 1;
            let m = run_msgs[i];
            if (m["actor"] == "self") == (tm["me"] == true) {
                side_ok += 1;
            }
            if let (Some(t), Some(r)) = (tm["t"].as_str().and_then(minutes), minutes(s(&m["t"]))) {
                timed += 1;
                if (r - t).abs() > 2 {
                    late += 1;
                }
            }
        }
        if missing > 0 {
            missing_by_conv.push(json!({"conversation": tc["title"], "missing": missing, "of": truth_msgs.len()}));
        }
        let ignore: Vec<&str> = tc["ignore"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        for (i, m) in run_msgs.iter().enumerate() {
            if used[i] {
                continue;
            }
            let text = s(&m["text"]);
            let n = norm(text);
            if ignore.iter().any(|g| { let g = norm(g); !g.is_empty() && (n.contains(&g) || g.contains(&n)) }) {
                continue;
            }
            extra += 1;
            if truth_msgs.iter().any(|tm| similar(s(&tm["text"]), text) >= 0.8) {
                dup += 1;
            }
        }
    }
    json!({"total": total, "found": found, "side_ok": side_ok, "timed": timed, "late": late, "extra": extra,
           "duplicates": dup, "split_conversations": split, "missing_by_conversation": missing_by_conv})
}

fn aliases_of(e: &Value) -> Vec<String> {
    let mut out = vec![norm(s(&e["name"]))];
    for a in e["aliases"].as_array().into_iter().flatten() {
        let a = s(a);
        out.push(norm(a.split_once(':').map(|(_, v)| v).unwrap_or(a)));
    }
    out.retain(|a| !a.is_empty());
    out
}

fn people(truth: &Value, dump: &Value) -> Value {
    let entities: Vec<(String, Vec<String>)> = dump["people"].as_array().into_iter().flatten()
        .filter(|e| e["status"] != "rejected")
        .map(|e| (s(&e["name"]).to_string(), aliases_of(e)))
        .collect();
    let matches = |names: &[String]| -> BTreeSet<usize> {
        entities.iter().enumerate()
            .filter(|(_, (_, al))| al.iter().any(|a| names.iter().any(|n| a == n || (n.chars().count() >= 4 && a.contains(n.as_str())))))
            .map(|(i, _)| i).collect()
    };
    let names = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().map(|a| norm(s(a))).filter(|a| !a.is_empty()).collect() };
    let persons = truth["persons"].as_array().cloned().unwrap_or_default();
    let mut owner: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let (mut recognised, mut split) = (0, 0);
    let mut missing = vec![];
    for p in &persons {
        let hit = matches(&names(&p["aliases"]));
        if hit.is_empty() {
            missing.push(s(&p["name"]).to_string());
        } else {
            recognised += 1;
            if hit.len() > 1 {
                split += 1;
            }
        }
        for i in hit {
            owner.entry(i).or_default().insert(s(&p["name"]).to_string());
        }
    }
    for i in matches(&names(&truth["self"])) {
        owner.entry(i).or_default().insert("我".into());
    }
    let wrong_merges: Vec<String> = owner.iter().filter(|(_, o)| o.len() > 1)
        .map(|(i, o)| format!("{}：{}", entities[*i].0, o.iter().cloned().collect::<Vec<_>>().join(" + "))).collect();
    let orgs = truth["orgs"].as_array().into_iter().flatten()
        .filter(|o| !matches(&[norm(s(o).split(" (").next().unwrap_or(""))]).is_empty() || !matches(&[norm(s(o))]).is_empty())
        .count();
    json!({"total": persons.len(), "recognised": recognised, "split": split, "wrong_merges": wrong_merges,
           "orgs_as_people": orgs, "orgs_total": truth["orgs"].as_array().map(Vec::len).unwrap_or(0), "missing": missing})
}

fn keyword_hit(item: &Value, text: &str) -> bool {
    let kws: Vec<&str> = item["keywords"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let t = text.to_lowercase();
    let hits = kws.iter().filter(|k| t.contains(&k.to_lowercase())).count();
    hits >= kws.len().min(2)
}

fn items(truth: &Value, dump: &Value) -> Value {
    let run: Vec<String> = dump["items"].as_array().into_iter().flatten()
        .filter(|i| i["state"] != "rejected")
        .map(|i| format!("{} {} {} {}", s(&i["title"]), s(&i["when"]), s(&i["start"]), s(&i["counterpart"])))
        .collect();
    let required = truth["required"].as_array().cloned().unwrap_or_default();
    let optional = truth["optional"].as_array().cloned().unwrap_or_default();
    let mut found = vec![];
    let mut missed = vec![];
    for r in &required {
        if run.iter().any(|t| keyword_hit(r, t)) { found.push(s(&r["text"]).to_string()) } else { missed.push(s(&r["text"]).to_string()) }
    }
    let optional_hit = optional.iter().filter(|o| run.iter().any(|t| keyword_hit(o, t))).count();
    let extra: Vec<String> = run.iter().filter(|t| !required.iter().chain(optional.iter()).any(|x| keyword_hit(x, t))).cloned().collect();
    json!({"required": required.len(), "found": found.len(), "missed": missed, "optional_hit": optional_hit,
           "extracted": run.len(), "extra": extra.len(), "extra_titles": extra})
}

/// Legacy activity blocks (`episodes`) as (start, end, text) minutes of the day.
fn episode_spans(dump: &Value, day: &str) -> Vec<(i64, i64, String)> {
    dump["episodes"].as_array().into_iter().flatten()
        .filter(|e| e["status"] != "superseded" && s(&e["from"]).starts_with(day))
        .filter_map(|e| {
            let (a, b) = (minutes(s(&e["from"]))?, minutes(s(&e["to"]))?);
            let text = format!("{} {}", s(&e["title"]), s(&e["summary"]));
            Some((a, b.max(a), text))
        })
        .collect()
}

/// Cross-source blocks: only a model reading counts as saying something; the rule anchors are not prose.
fn block_spans(dump: &Value, day: &str) -> Vec<(i64, i64, String)> {
    dump["blocks"].as_array().into_iter().flatten()
        .filter(|b| s(&b["from"]).starts_with(day))
        .filter_map(|b| {
            let (a, e) = (minutes(s(&b["from"]))?, minutes(s(&b["to"]))?);
            let text = if b["read"] == true { s(&b["text"]).to_string() } else { String::new() };
            Some((a, e.max(a), text))
        })
        .collect()
}

fn activity(truth: &Value, blocks: Vec<(i64, i64, String)>) -> Value {
    let said: Vec<&(i64, i64, String)> = blocks.iter().filter(|b| !b.2.trim().is_empty()).collect();
    let mut right = 0;
    let mut wrong = vec![];
    let mut blank = 0;
    let periods = truth["periods"].as_array().cloned().unwrap_or_default();
    for p in &periods {
        let (Some(a), Some(b)) = (minutes(s(&p["from"])), minutes(s(&p["to"]))) else { continue };
        let mut over: Vec<(i64, &String)> = said.iter().map(|x| ((x.1.min(b) - x.0.max(a)).max(0), &x.2)).filter(|(o, _)| *o > 0).collect();
        if over.is_empty() {
            blank += 1;
            wrong.push(format!("{}–{} 没有活动块", s(&p["from"]), s(&p["to"])));
            continue;
        }
        over.sort_by(|x, y| y.0.cmp(&x.0));
        let covered: i64 = over.iter().map(|x| x.0).sum();
        let (mut acc, mut text) = (0, String::new());
        for (o, t) in over {
            text.push_str(t);
            text.push(' ');
            acc += o;
            if acc * 10 >= covered * 6 {
                break;
            }
        }
        let t = text.to_lowercase();
        if p["keywords"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|k| t.contains(&k.to_lowercase())) {
            right += 1;
        } else {
            wrong.push(format!("{}–{} {}", s(&p["from"]), s(&p["to"]), s(&p["what"])));
        }
    }
    let mut lens: Vec<i64> = blocks.iter().map(|b| b.1 - b.0).collect();
    lens.sort();
    let mut sorted: Vec<&(i64, i64, String)> = blocks.iter().collect();
    sorted.sort();
    let overlaps = sorted.windows(2).filter(|w| w[1].0 < w[0].1).count();
    json!({"periods": periods.len(), "right": right, "blank": blank, "wrong": wrong, "blocks": blocks.len(),
           "blocks_with_text": said.len(), "median_minutes": lens.get(lens.len() / 2).copied().unwrap_or(0),
           "under_a_minute": lens.iter().filter(|l| **l < 1).count(), "overlaps": overlaps})
}

fn cost(run: &Path) -> Value {
    let lines: Vec<Value> = std::fs::read_to_string(run.join("calls.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let tokens = |k: &str| lines.iter().filter_map(|l| l[k].as_u64()).sum::<u64>();
    let mut by_model: BTreeMap<String, usize> = BTreeMap::new();
    for l in &lines {
        *by_model.entry(s(&l["model"]).to_string()).or_default() += 1;
    }
    let db = run.join("root/timeline.sqlite");
    let cpu = std::process::Command::new("sqlite3")
        .arg(format!("file:{}?mode=ro", db.display()))
        .arg("SELECT COALESCE(SUM(cpu_ms),0) FROM jobs WHERE state='done'")
        .output().ok().and_then(|o| String::from_utf8(o.stdout).ok()).and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0);
    json!({"calls": lines.len(), "cached": lines.iter().filter(|l| l["hit"] == true).count(),
           "prompt_tokens": tokens("prompt_tokens"), "completion_tokens": tokens("completion_tokens"),
           "by_model": by_model, "cpu_minutes": (cpu as f64 / 60000.0 * 10.0).round() / 10.0})
}

pub fn score(run: &Path, truth_path: &Path) -> (Value, String) {
    let truth: Value = serde_json::from_str(&std::fs::read_to_string(truth_path).expect("truth file")).expect("truth json");
    let dump: Value = serde_json::from_str(&std::fs::read_to_string(run.join("dump.json")).expect("dump.json")).expect("dump json");
    let day = &s(&truth["day"])[5..]; // "MM-DD", the dump's date prefix
    let m = messages(&truth["messages"], &dump, day);
    let p = people(&truth["people"], &dump);
    let i = items(&truth["items"], &dump);
    let a = activity(&truth["activity"], episode_spans(&dump, day));
    let b = activity(&truth["activity"], block_spans(&dump, day));
    let c = cost(run);
    let q = truth["questions"]["items"].as_array().map(Vec::len).unwrap_or(0);
    let n = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0) as usize;

    let mut o = String::new();
    let _ = writeln!(o, "# 标准日成绩单 {} · {}\n", s(&truth["day"]), run.file_name().unwrap().to_string_lossy());
    let _ = writeln!(o, "| 项 | 结果 |\n|---|---|");
    let _ = writeln!(o, "| 消息 | 找回 {}/{}（{}）；发送方对 {}；时间偏差超过 2 分钟 {}/{}；多出 {} 条（其中重复 {}）；同一会话被拆成多个 {} 处 |",
        n(&m, "found"), n(&m, "total"), pct(n(&m, "found"), n(&m, "total")), pct(n(&m, "side_ok"), n(&m, "found")),
        n(&m, "late"), n(&m, "timed"), n(&m, "extra"), n(&m, "duplicates"), n(&m, "split_conversations"));
    let _ = writeln!(o, "| 人物 | 认出 {}/{}；一人多卡 {}；合错 {}；机构当成人 {}/{} |",
        n(&p, "recognised"), n(&p, "total"), n(&p, "split"), p["wrong_merges"].as_array().map(Vec::len).unwrap_or(0), n(&p, "orgs_as_people"), n(&p, "orgs_total"));
    let _ = writeln!(o, "| 承诺与日程 | 抽到 {}/{}；漏 {}；多出 {}（共抽出 {} 条，可有可无的命中 {}） |",
        n(&i, "found"), n(&i, "required"), i["missed"].as_array().map(Vec::len).unwrap_or(0), n(&i, "extra"), n(&i, "extracted"), n(&i, "optional_hit"));
    let _ = writeln!(o, "| 活动 | 说对 {}/{} 个时段（{} 个没有活动块）；全天 {} 块，有概括的 {} 块，中位长度 {} 分钟 |",
        n(&a, "right"), n(&a, "periods"), n(&a, "blank"), n(&a, "blocks"), n(&a, "blocks_with_text"), n(&a, "median_minutes"));
    let _ = writeln!(o, "| 跨来源块 | 说对 {}/{} 个时段（{} 个没有块）；全天 {} 块，读过的 {} 块，中位长度 {} 分钟，短于 1 分钟 {} 块 |",
        n(&b, "right"), n(&b, "periods"), n(&b, "blank"), n(&b, "blocks"), n(&b, "blocks_with_text"), n(&b, "median_minutes"), n(&b, "under_a_minute"));
    let _ = writeln!(o, "| 问答 | {} 个固定问题，暂未自动评分 |", q);
    let _ = writeln!(o, "| 成本 | 模型调用 {} 次（缓存命中 {}）；输入 {} / 输出 {} token；后台 CPU {} 分钟 |\n",
        n(&c, "calls"), n(&c, "cached"), c["prompt_tokens"], c["completion_tokens"], c["cpu_minutes"]);
    let _ = writeln!(o, "## 明细\n");
    for x in m["missing_by_conversation"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "- 消息缺失：{} 缺 {}/{}", s(&x["conversation"]), x["missing"], x["of"]);
    }
    for x in p["missing"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "- 没认出的人：{}", s(x));
    }
    for x in p["wrong_merges"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "- 合错：{}", s(x));
    }
    for x in i["missed"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "- 漏抽：{}", s(x));
    }
    for x in i["extra_titles"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "- 多抽：{}", s(x));
    }
    for x in a["wrong"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "- 时段没说对：{}", s(x));
    }
    for x in b["wrong"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "- 跨来源块没说对：{}", s(x));
    }
    let card = json!({"day": truth["day"], "run": run.file_name().unwrap().to_string_lossy(), "messages": m, "people": p,
                      "items": i, "activity": a, "blocks": b, "questions": {"total": q, "graded": false}, "cost": c});
    (card, o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_is_lenient_on_ocr_noise_and_strict_on_short_text() {
        assert!(similar("没妄自菲薄", "没妄目非簿") < 0.6);
        assert!(similar("一万多工资在长沙不错了", "一万多工资在长沙不错了。") > 0.95);
        assert!(similar("密码可以改了，然后可以设人脸识别", "密码可以改了然后可以设人脸识别") > 0.95);
        assert_eq!(similar("有", "有"), 1.0);
        assert_eq!(similar("有", "有吧"), 0.0);
    }

    #[test]
    fn minutes_read_both_formats() {
        assert_eq!(minutes("10:12"), Some(612));
        assert_eq!(minutes("11-23 10:12:46"), Some(612));
    }

    #[test]
    fn a_small_run_is_graded_row_by_row() {
        let truth = json!({
            "messages": {"conversations": [{"app": "微信", "title": "A（3）", "messages": [
                {"t": "10:00", "me": true, "text": "明天下午三点开会"}, {"t": "10:01", "me": false, "text": "好的收到没问题"}],
                "ignore": ["昨天的旧消息"]}]},
            "people": {"self": ["我"], "persons": [{"name": "甲", "aliases": ["甲某"]}, {"name": "乙", "aliases": ["乙某"]}], "orgs": ["HPC (SLAI)"]},
            "items": {"required": [{"text": "开会", "keywords": ["开会", "三点"]}], "optional": []},
            "activity": {"periods": [{"from": "10:00", "to": "11:00", "what": "聊天", "keywords": ["微信"]}]}
        });
        let dump = json!({
            "conversations": [{"kind": "chat", "app": "微信", "title": "A", "messages": [
                {"t": "11-23 10:06:00", "actor": "self", "text": "明天下午三点开会"},
                {"t": "11-23 10:01:30", "actor": "other", "text": "好的收到没问题"},
                {"t": "11-23 10:02:00", "actor": "other", "text": "昨天的旧消息"},
                {"t": "11-23 10:03:00", "actor": "other", "text": "好的收到没问题"},
                {"t": "11-23 10:04:00", "actor": "other", "text": "[图片]"}]}],
            "people": [{"name": "甲某", "status": "confirmed", "aliases": ["handle:甲某", "handle:乙某"]}, {"name": "HPC", "status": "candidate", "aliases": ["email:hpc"]}],
            "items": [{"title": "下午三点开会", "state": "pending"}, {"title": "买咖啡", "state": "pending"}],
            "episodes": [{"from": "11-23 10:00:00", "to": "11-23 10:50:00", "status": "draft", "title": "微信聊天", "summary": ""}]
        });
        let m = messages(&truth["messages"], &dump, "11-23");
        assert_eq!((m["found"].as_u64(), m["side_ok"].as_u64(), m["late"].as_u64(), m["extra"].as_u64(), m["duplicates"].as_u64()),
                   (Some(2), Some(2), Some(1), Some(1), Some(1)));
        let p = people(&truth["people"], &dump);
        assert_eq!((p["recognised"].as_u64(), p["wrong_merges"].as_array().unwrap().len(), p["orgs_as_people"].as_u64()), (Some(2), 1, Some(1)));
        let i = items(&truth["items"], &dump);
        assert_eq!((i["found"].as_u64(), i["extra"].as_u64()), (Some(1), Some(1)));
        let a = activity(&truth["activity"], episode_spans(&dump, "11-23"));
        assert_eq!(a["right"].as_u64(), Some(1));
    }
}
