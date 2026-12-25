//! Offline usage reporting. Never serialize raw records into a report.
use crate::{config::Config, store};
use chrono::{DateTime, Days, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(clap::Args)]
pub struct Options {
    /// Calendar days including today
    #[arg(long,default_value_t=30,value_parser=clap::value_parser!(u32).range(1..=3660))]
    days: u32,
    /// Open a standalone local HTML file
    #[arg(long, conflicts_with = "json")]
    html: bool,
    /// Save HTML without opening a browser (unless --html is also given)
    #[arg(long, conflicts_with = "json")]
    output: Option<PathBuf>,
    #[arg(long)]
    json: bool,
    /// Group by UTC instead of local calendar days
    #[arg(long)]
    utc: bool,
    /// Filter by the exact upstream model
    #[arg(long)]
    model: Option<String>,
    /// Override rates in USD per million tokens (defaults to ~/.atp/prices.json)
    #[arg(long)]
    prices: Option<PathBuf>,
}

#[derive(Default, Serialize, Debug)]
struct Row {
    day: String,
    model: String,
    requests: u64,
    errors: u64,
    input: u64,
    cached: u64,
    write: u64,
    output: u64,
    cost: Option<f64>,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Rate {
    input: f64,
    cached: f64,
    output: f64,
    write: Option<f64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tariff {
    standard: Rate,
    long: Option<Rate>,
    threshold: Option<u64>,
}
type Prices = BTreeMap<String, Tariff>;
fn price(model: &str, n: u64, prices: &Prices) -> Option<Rate> {
    if let Some(p) = prices.get(model) {
        return if p.threshold.is_some_and(|limit| n > limit) {
            p.long
        } else {
            Some(p.standard)
        };
    }
    let name = model
        .get(..model.len().saturating_sub(11))
        .filter(|_| {
            let tail = &model[model.len().saturating_sub(11)..];
            tail.starts_with('-')
                && chrono::NaiveDate::parse_from_str(&tail[1..], "%Y-%m-%d").is_ok()
        })
        .unwrap_or(model);
    let (input, cached, output, extended) = match name {
        "gpt-6.3-astra" => (8., 0.4, 40., true),
        "gpt-6.2-sol" => (2., 0.1, 10., true),
        "gpt-5.4-nano" => (0.2, 0.02, 1.25, false),
        "gpt-5.4-mini" => (0.75, 0.075, 4.5, false),
        "gpt-5.4" => (2.5, 0.25, 15., true),
        "gpt-5.5" => (5., 0.5, 30., true),
        "gpt-5.2" => (1.75, 0.175, 14., false),
        "gpt-5-mini" => (0.25, 0.025, 2., false),
        "gpt-4.1" => (2., 0.5, 8., false),
        _ => return None,
    };
    let long = extended && n > 272_000;
    Some(Rate {
        input: if long { input * 2. } else { input },
        cached: if long { cached * 2. } else { cached },
        output: if long { output * 1.5 } else { output },
        write: None,
    })
}

/// Responses input is inclusive; Messages stores disjoint values. Reasoning is already part of output.
pub fn counts(u: &Value) -> [u64; 4] {
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let input = n(&u["input_tokens"]);
    let output = n(&u["output_tokens"]);
    let d = &u["input_tokens_details"];
    if d.is_object() {
        let cached = n(&d["cached_tokens"]).min(input);
        let write = n(&d["cache_write_tokens"]).min(input - cached);
        [input - cached - write, cached, write, output]
    } else {
        [
            input,
            n(&u["cache_read_input_tokens"]),
            n(&u["cache_creation_input_tokens"]),
            output,
        ]
    }
}
fn estimate(model: &str, tokens: [u64; 4], prices: &Prices) -> Option<f64> {
    let [i, c, w, o] = tokens;
    let r = price(model, i.checked_add(c)?.checked_add(w)?, prices)?;
    let usd = (i as f64 * r.input
        + c as f64 * r.cached
        + w as f64 * r.write.unwrap_or(r.input)
        + o as f64 * r.output)
        / 1e6;
    usd.is_finite().then_some(usd)
}
fn collect(
    reader: impl BufRead,
    opts: &Options,
    prices: &Prices,
    now: DateTime<Utc>,
) -> Result<Value> {
    let calendar = |t: DateTime<Utc>| {
        if opts.utc {
            t.date_naive()
        } else {
            t.with_timezone(&Local).date_naive()
        }
    };
    let end = calendar(now);
    let start = end - Days::new((opts.days - 1) as u64);
    let days: Vec<_> = (0..opts.days)
        .map(|d| (start + Days::new(d.into())).to_string())
        .collect();
    let mut rows = BTreeMap::new();
    let mut skipped = 0;
    for line in reader.lines() {
        let line = line?;
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            skipped += 1;
            continue;
        };
        let Some(t) = v["t"]
            .as_str()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        else {
            skipped += 1;
            continue;
        };
        let day = calendar(t.to_utc());
        if day < start || day > end {
            continue;
        }
        let model = v["upstreamModel"].as_str().unwrap_or("unknown");
        if opts.model.as_deref().is_some_and(|m| m != model) {
            continue;
        }
        let row = rows.entry((day, model.to_owned())).or_insert_with(|| Row {
            day: day.to_string(),
            model: model
                .chars()
                .filter(|c| !c.is_control())
                .take(150)
                .collect(),
            cost: Some(0.),
            ..Default::default()
        });
        let u = &v["usage"];
        let [i, c, w, o] = counts(u);
        row.requests += 1;
        row.errors += u64::from(!v["error"].is_null() || v["stop"] == "error");
        for (field, n) in [
            (&mut row.input, i),
            (&mut row.cached, c),
            (&mut row.write, w),
            (&mut row.output, o),
        ] {
            *field = field.checked_add(n).ok_or("usage overflow")?;
        }
        if !u["input_tokens"].is_u64() || !u["output_tokens"].is_u64() || [i, c, w, o] == [0; 4] {
            skipped += 1;
            continue;
        }
        row.cost = row
            .cost
            .zip(estimate(model, [i, c, w, o], prices))
            .map(|(a, b)| a + b);
    }
    let timezone = if opts.utc {
        "UTC".to_owned()
    } else {
        format!("Local (UTC{})", now.with_timezone(&Local).offset())
    };
    Ok(
        json!({"days":days,"timezone":timezone,"rows":rows.into_values().collect::<Vec<_>>(),"skipped":skipped,"currency":"USD","pricing":if prices.is_empty(){"OpenAI Standard 2026-12-25"}else{"OpenAI Standard + overrides"}}),
    )
}
fn html(report: &Value) -> String {
    include_str!("report.html").replacen(
        "__ATP_REPORT_JSON__",
        &report.to_string().replace('<', "\\u003c"),
        1,
    )
}
fn display(r: &Value) {
    println!(
        "{:<12} {:>8} {:>13} {:>13} {:>11} {:>11}  {:>10}",
        "Date", "Requests", "Input", "Cache read", "Cache write", "Output", "API USD ~"
    );
    let mut total = 0.;
    let mut missing = false;
    for day in r["days"].as_array().unwrap() {
        let mut a = [0u128; 5];
        let mut usd = 0.;
        let mut partial = false;
        for row in r["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["day"] == *day)
        {
            for (i, k) in ["requests", "input", "cached", "write", "output"]
                .iter()
                .enumerate()
            {
                a[i] += row[*k].as_u64().unwrap() as u128;
            }
            if let Some(c) = row["cost"].as_f64() {
                usd += c
            } else {
                partial = true
            }
        }
        total += usd;
        missing |= partial;
        println!(
            "{:<12} {:>8} {:>13} {:>13} {:>11} {:>11}  {:>10.4}{}",
            day.as_str().unwrap(),
            a[0],
            a[1],
            a[2],
            a[3],
            a[4],
            usd,
            if partial { "*" } else { "" }
        );
    }
    println!(
        "Estimated API equivalent: ${total:.4} (not an invoice) · {} · skipped/unmetered: {}",
        r["timezone"].as_str().unwrap(),
        r["skipped"]
    );
    if missing {
        println!("* Partial: unpriced models excluded. Supply --prices FILE.")
    }
}

pub fn run(opts: Options) -> Result<()> {
    let path = Config::load()
        .usage_log
        .ok_or("usage logging disabled (USAGE_LOG is empty)")?;
    let price_path = opts
        .prices
        .clone()
        .unwrap_or_else(|| store::path("prices.json"));
    let prices: Prices = match fs::read(&price_path) {
        Ok(b) => serde_json::from_slice(&b)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && opts.prices.is_none() => {
            Prices::new()
        }
        Err(e) => return Err(e.into()),
    };
    for p in prices.values() {
        if p.threshold.is_some() != p.long.is_some() {
            return Err("specify long and threshold together".into());
        }
        for r in [Some(p.standard), p.long].into_iter().flatten() {
            if [r.input, r.cached, r.output, r.write.unwrap_or(0.)]
                .iter()
                .any(|&v| !(0.0..=1e9).contains(&v))
            {
                return Err("invalid API rate".into());
            }
        }
    }
    let file: Box<dyn BufRead> = match fs::File::open(path) {
        Ok(f) => Box::new(BufReader::new(f)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Box::new(std::io::empty()),
        Err(e) => return Err(e.into()),
    };
    let report = collect(file, &opts, &prices, Utc::now())?;
    if opts.json {
        println!("{report}")
    } else if opts.html || opts.output.is_some() {
        let out = if let Some(p) = opts.output {
            p
        } else {
            let dir = store::path("reports");
            fs::create_dir_all(&dir)?;
            dir.join(format!("usage-{}.html", uuid::Uuid::new_v4()))
        };
        let mut open = fs::OpenOptions::new();
        open.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        open.open(&out)?.write_all(html(&report).as_bytes())?;
        let path = out.canonicalize()?;
        println!("{}", path.display());
        if opts.html {
            let url = reqwest::Url::from_file_path(path).map_err(|_| "bad HTML path")?;
            webbrowser::open(url.as_str())?;
        }
    } else {
        display(&report)
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_does_not_count_twice() {
        let a = counts(
            &json!({"input_tokens":80,"input_tokens_details":{"cached_tokens":30,"cache_write_tokens":10},"output_tokens":9}),
        );
        assert_eq!(a, [40, 30, 10, 9]);
        assert_eq!(
            a,
            counts(
                &json!({"input_tokens":40,"cache_read_input_tokens":30,"cache_creation_input_tokens":10,"output_tokens":9})
            )
        );
    }
    #[test]
    fn per_request_prices() {
        let p = Prices::new();
        assert_eq!(
            estimate("gpt-6.3-astra", [272000, 0, 0, 0], &p),
            Some(2.176)
        );
        assert_eq!(
            estimate("gpt-6.3-astra", [272000, 1, 0, 0], &p),
            Some(4.3520008)
        );
        assert_eq!(
            estimate("gpt-5.4-nano-2026-03-17", [0, 1000000, 0, 0], &p),
            Some(0.02)
        );
        assert_eq!(estimate("unknown", [1; 4], &p), None);
    }
    #[test]
    fn day_boundaries_and_redaction() {
        let opts = Options {
            days: 2,
            utc: true,
            html: false,
            json: false,
            prices: None,
            model: None,
            output: None,
        };
        let line = json!({"t":"2026-01-02T01:00:00+08:00","upstreamModel":"</script>unsafe","session":"private-marker","usage":{"input_tokens":5,"output_tokens":1}});
        let r = collect(
            format!("bad\n{line}\n").as_bytes(),
            &opts,
            &Prices::new(),
            "2026-01-02T12:00:00Z".parse().unwrap(),
        )
        .unwrap();
        assert_eq!(r["rows"][0]["day"], "2026-01-01");
        assert_eq!(r["skipped"], 1);
        assert!(r["rows"][0]["cost"].is_null());
        let s = html(&r);
        assert!(
            !s.contains("private-marker")
                && !s.contains("</script>unsafe")
                && !s.contains("__ATP_REPORT_JSON__")
        );
    }
}
