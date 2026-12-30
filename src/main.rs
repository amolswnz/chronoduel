use std::{error::Error, fs, process::Command};

/// First http(s) URL on each line, so plain lines, bullets and markdown links all work.
fn parse_urls(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| {
            let start = line.find("http://").or_else(|| line.find("https://"))?;
            line[start..].split([' ', '\t', ')', '>', '|']).next()
        })
        .collect()
}

fn path(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.find('/').map_or("/", |i| &rest[i..])
}

/// Time in ms to download the page, following redirects. HTTP 4xx/5xx is an error.
/// Covers the HTML only; `--lighthouse` covers the whole page.
fn load_time(url: &str) -> Result<f64, Box<dyn Error>> {
    let out = Command::new("curl")
        .args(["-gfsSL", "--compressed", "--max-time", "60", "-o", "/dev/null"])
        .args(["-w", "%{time_total}", url])
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().into());
    }
    Ok(String::from_utf8(out.stdout)?.parse::<f64>()? * 1000.0)
}

/// Largest Contentful Paint in ms, from Lighthouse's desktop preset in headless Chrome.
fn lighthouse_lcp(url: &str) -> Result<f64, Box<dyn Error>> {
    let out = Command::new("npx")
        .args(["--yes", "lighthouse@13", url, "--quiet", "--output=json", "--preset=desktop"])
        .args(["--only-audits=largest-contentful-paint", "--chrome-flags=--headless=new"])
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().into());
    }
    parse_lcp(&out.stdout)
}

fn parse_lcp(report: &[u8]) -> Result<f64, Box<dyn Error>> {
    let report: serde_json::Value = serde_json::from_slice(report)?;
    report["audits"]["largest-contentful-paint"]["numericValue"]
        .as_f64()
        .ok_or_else(|| format!("no LCP in report: {}", report["runtimeError"]).into())
}

/// Median of `runs` per URL, alternating so load on the machine affects both sites equally.
fn compare(a: &str, b: &str, lighthouse: bool, runs: usize) -> [Option<f64>; 2] {
    let measure = if lighthouse { lighthouse_lcp } else { load_time };
    let urls = [a, b];
    // Untimed first request: a cold cache would otherwise swamp the real difference.
    let ok = urls.map(|u| load_time(u).inspect_err(|e| eprintln!("{u}: {e}")).is_ok());
    let mut times = [vec![], vec![]];
    for run in 1..=runs {
        for i in 0..2 {
            if ok[i] {
                eprintln!("run {run}/{runs} {}", urls[i]);
                times[i].extend(measure(urls[i]).inspect_err(|e| eprintln!("{}: {e}", urls[i])));
            }
        }
    }
    times.map(median)
}

fn median(mut times: Vec<f64>) -> Option<f64> {
    times.sort_by(f64::total_cmp);
    let upper = times.get(times.len() / 2)?;
    Some((times[(times.len() - 1) / 2] + upper) / 2.0)
}

fn row(label: &str, a: Option<f64>, b: Option<f64>) -> String {
    let ms = |t: Option<f64>| t.map_or("error".into(), |t| format!("{t:.0}ms"));
    let (diff, percent) = match (a, b) {
        (Some(a), Some(b)) => (
            format!("{:+.0}ms", b - a),
            format!("{:+.0}%", (b - a) / a * 100.0),
        ),
        _ => ("-".into(), "-".into()),
    };
    format!("| {label} | {} | {} | {diff} | {percent} |\n", ms(a), ms(b))
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<(bool, usize), String> {
    let usage = "usage: compare-tool [--lighthouse] [--runs N]   (N is 1 or more, default 1)";
    let (mut lighthouse, mut runs) = (false, 1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--lighthouse" => lighthouse = true,
            "--runs" => {
                runs = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).ok_or(usage)?
            }
            _ => return Err(usage.into()),
        }
    }
    Ok((lighthouse, runs))
}

fn main() -> Result<(), Box<dyn Error>> {
    let (lighthouse, runs) = parse_args(std::env::args().skip(1))?;
    let read = |file| fs::read_to_string(file).map_err(|e| format!("{file}: {e}"));
    let (text_a, text_b) = (read("sitea.md")?, read("siteb.md")?);
    let (urls_a, urls_b) = (parse_urls(&text_a), parse_urls(&text_b));
    if urls_a.is_empty() || urls_a.len() != urls_b.len() {
        return Err(format!(
            "both files need the same number of URLs (sitea.md: {}, siteb.md: {})",
            urls_a.len(),
            urls_b.len()
        )
        .into());
    }

    let mut table = String::from(
        "| url | site a | site b | difference | percentage |\n|---|---|---|---|---|\n",
    );
    print!("{table}");
    for (a, b) in urls_a.into_iter().zip(urls_b) {
        let label = if path(a) == path(b) {
            path(a).to_string()
        } else {
            format!("{} → {}", path(a), path(b))
        };
        let [time_a, time_b] = compare(a, b, lighthouse, runs);
        let line = row(&label, time_a, time_b);
        print!("{line}");
        table += &line;
        // Saved after every page so an interrupted run keeps its rows.
        fs::write("results.md", &table)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls_from_markdown() {
        let text = "# Site\n\nhttps://a.com/x\n- http://a.com/y\n- [z](https://a.com/z)\n";
        assert_eq!(parse_urls(text), ["https://a.com/x", "http://a.com/y", "https://a.com/z"]);
        assert_eq!(path("https://a.com/x/y"), "/x/y");
        assert_eq!(path("https://a.com"), "/");
    }

    #[test]
    fn median_ignores_outliers() {
        assert_eq!(median(vec![900.0, 20.0, 22.0, 21.0, 19.0]), Some(21.0));
        assert_eq!(median(vec![30.0, 20.0]), Some(25.0));
        assert_eq!(median(vec![]), None);
    }

    #[test]
    fn parses_args() {
        let parse = |s: &str| parse_args(s.split_whitespace().map(String::from));
        assert_eq!(parse(""), Ok((false, 1)));
        assert_eq!(parse("--lighthouse"), Ok((true, 1)));
        assert_eq!(parse("--runs 5 --lighthouse"), Ok((true, 5)));
        for bad in ["--runs", "--runs 0", "--runs x", "--bogus"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_lcp_from_report() {
        let report = br#"{"audits":{"largest-contentful-paint":{"numericValue":725.5}}}"#;
        assert_eq!(parse_lcp(report).unwrap(), 725.5);
        assert!(parse_lcp(br#"{"runtimeError":{"code":"NO_FCP"},"audits":{}}"#).is_err());
    }

    #[test]
    fn formats_rows() {
        assert_eq!(row("test", Some(20.0), Some(30.0)), "| test | 20ms | 30ms | +10ms | +50% |\n");
        assert_eq!(row("test", Some(40.0), Some(30.0)), "| test | 40ms | 30ms | -10ms | -25% |\n");
        assert_eq!(row("test", None, Some(30.0)), "| test | error | 30ms | - | - |\n");
    }
}
