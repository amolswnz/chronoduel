use std::{
    env,
    error::Error,
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread::sleep,
    time::Duration,
};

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
/// Covers the HTML only; `--fast` and `--lighthouse` load the whole page.
fn load_time(url: &str) -> Result<Vec<f64>, Box<dyn Error>> {
    let out = Command::new("curl")
        .args(["-gfsSL", "--compressed", "--max-time", "60", "-o", "/dev/null"])
        .args(["-w", "%{time_total}", url])
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().into());
    }
    Ok(vec![String::from_utf8(out.stdout)?.parse::<f64>()? * 1000.0])
}

/// One headless Chrome shared by every browser run; closed when dropped.
struct Chrome {
    process: Child,
    profile: PathBuf,
    port: String,
}

impl Chrome {
    fn start() -> Result<Self, Box<dyn Error>> {
        // shortcut: default path is macOS only, set CHROME_PATH elsewhere.
        let path = env::var("CHROME_PATH").unwrap_or_else(|_| {
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into()
        });
        let profile = env::temp_dir().join(format!("chronoduel-{}", std::process::id()));
        let process = Command::new(&path)
            .args(["--headless=new", "--remote-debugging-port=0", "--no-first-run"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{path}: {e}"))?;
        let mut chrome = Chrome { process, profile, port: String::new() };
        // Chrome picks a free port and writes it to this file once it is ready.
        for _ in 0..100 {
            let file = fs::read_to_string(chrome.profile.join("DevToolsActivePort"));
            if let Some((port, _)) = file.unwrap_or_default().split_once('\n') {
                chrome.port = port.into();
                return Ok(chrome);
            }
            sleep(Duration::from_millis(100));
        }
        Err("Chrome did not start within 10s".into())
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = fs::remove_dir_all(&self.profile);
    }
}

/// Largest Contentful Paint in ms, from Lighthouse's desktop preset in headless Chrome.
fn lighthouse_lcp(url: &str, chrome: &Chrome) -> Result<Vec<f64>, Box<dyn Error>> {
    let out = Command::new("npx")
        .args(["--yes", "lighthouse@13", url, "--quiet", "--output=json", "--preset=desktop"])
        .args(["--only-audits=largest-contentful-paint", "--disable-full-page-screenshot"])
        .arg(format!("--port={}", chrome.port))
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().into());
    }
    Ok(vec![parse_lcp(&out.stdout)?])
}

/// Largest Contentful Paint in ms as Chrome saw it, without Lighthouse's throttling,
/// followed by the DevTools network stats that `stats_row` prints.
fn fast_lcp(url: &str, chrome: &Chrome) -> Result<Vec<f64>, Box<dyn Error>> {
    let out = Command::new("node")
        .args(["-e", include_str!("fast_lcp.js"), &chrome.port, url])
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().into());
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn parse_lcp(report: &[u8]) -> Result<f64, Box<dyn Error>> {
    let report: serde_json::Value = serde_json::from_slice(report)?;
    report["audits"]["largest-contentful-paint"]["numericValue"]
        .as_f64()
        .ok_or_else(|| format!("no LCP in report: {}", report["runtimeError"]).into())
}

/// The headline time in ms, then any extra stats.
type Measure = dyn Fn(&str) -> Result<Vec<f64>, Box<dyn Error>>;

/// Median of each value over `runs` per URL (empty if the page failed), alternating so load on the machine affects both sites equally.
fn compare(a: &str, b: &str, measure: &Measure, runs: usize) -> [Vec<f64>; 2] {
    let urls = [a, b];
    // Untimed first request: a cold cache would otherwise swamp the real difference.
    let ok = urls.map(|u| load_time(u).inspect_err(|e| eprintln!("{u}: {e}")).is_ok());
    let mut samples: [Vec<Vec<f64>>; 2] = [vec![], vec![]];
    for run in 1..=runs {
        for i in 0..2 {
            if ok[i] {
                eprintln!("run {run}/{runs} {}", urls[i]);
                samples[i].extend(measure(urls[i]).inspect_err(|e| eprintln!("{}: {e}", urls[i])));
            }
        }
    }
    samples.map(|runs| {
        let values = runs.first().map_or(0, Vec::len);
        (0..values).filter_map(|v| median(runs.iter().map(|run| run[v]).collect())).collect()
    })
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

/// One row of the network stats, in the units Chrome DevTools uses.
fn stats_row(label: &str, site: &str, stats: &[f64]) -> String {
    let &[requests, transferred, resources, finish, dom_ready, load] = stats else {
        return String::new();
    };
    // Only the difference row carries signs.
    let sign = |v: f64| match (site, v < 0.0) {
        ("difference", false) => "+",
        ("difference", true) => "-",
        _ => "",
    };
    let time = |v: f64| match v.abs() {
        ms if ms < 1000.0 => format!("{}{ms:.0} ms", sign(v)),
        ms => format!("{}{:.2} s", sign(v), ms / 1000.0),
    };
    let size = |v: f64| match v.abs() {
        bytes if bytes < 1e6 => format!("{}{:.0} kB", sign(v), bytes / 1e3),
        bytes => format!("{}{:.1} MB", sign(v), bytes / 1e6),
    };
    format!(
        "| {label} | {site} | {}{:.0} | {} | {} | {} | {} | {} |\n",
        sign(requests),
        requests.abs(),
        size(transferred),
        size(resources),
        time(finish),
        time(dom_ready),
        time(load)
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

fn html_table(table: &str) -> String {
    let mut rows = String::new();
    for (i, line) in table.lines().enumerate().filter(|(i, _)| *i != 1) {
        let is_difference = i > 0 && line.contains("| difference |");
        rows += if is_difference { "<tr class=difference>" } else { "<tr>" };
        for cell in line.trim_matches('|').split('|').map(str::trim) {
            let class = match cell.as_bytes() {
                [b'+', b'1'..=b'9', ..] => " class=slower",
                [b'-', b'1'..=b'9', ..] => " class=faster",
                _ => "",
            };
            rows += &if i == 0 {
                format!("<th scope=col>{}</th>", escape(cell))
            } else {
                format!("<td{class}>{}</td>", escape(cell))
            };
        }
        rows += "</tr>\n";
    }
    format!("<table>\n{rows}</table>\n")
}

/// The markdown results tables as a standalone page.
fn to_html(table: &str, stats: &str, url_a: &str, url_b: &str) -> String {
    let site = |url: &str| escape(url.strip_suffix(path(url)).unwrap_or(url));
    let stats = if stats.is_empty() {
        String::new()
    } else {
        format!("<h2>Network stats</h2>\n{}", html_table(stats))
    };
    format!(
        "<!DOCTYPE html>
<html lang=en>
<meta charset=utf-8>
<meta name=viewport content='width=device-width'>
<title>Page load comparison</title>
<style>
body {{ font: 16px system-ui; margin: 2rem }}
table {{ border-collapse: collapse }}
th, td {{ padding: .4rem .8rem; border-bottom: 1px solid #ccc; text-align: right; white-space: nowrap }}
th:first-child, td:first-child {{ text-align: left; white-space: normal }}
.difference {{ font-weight: bold; background: #e8eef7 }}
.slower {{ color: #b00020 }}
.faster {{ color: #00692b }}
</style>
<h1>Page load comparison</h1>
<p>Site a: {}<br>Site b: {}<br>Plus means site b is slower.</p>
{}{stats}</html>
",
        site(url_a),
        site(url_b),
        html_table(table)
    )
}

#[derive(Debug, PartialEq)]
enum Mode {
    Html,
    Fast,
    Lighthouse,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<(Mode, usize), String> {
    let usage = "usage: chronoduel [--fast | --lighthouse] [--runs N] | --version   (N is 1 or more, default 1)";
    let (mut mode, mut runs) = (Mode::Html, 1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fast" => mode = Mode::Fast,
            "--lighthouse" => mode = Mode::Lighthouse,
            "--runs" => {
                runs = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).ok_or(usage)?
            }
            _ => return Err(usage.into()),
        }
    }
    Ok((mode, runs))
}

fn main() -> Result<(), Box<dyn Error>> {
    if env::args().skip(1).any(|arg| arg == "--version") {
        println!("chronoduel {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (mode, runs) = parse_args(env::args().skip(1))?;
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

    let measure: Box<Measure> = match mode {
        Mode::Html => Box::new(load_time),
        Mode::Fast => {
            let chrome = Chrome::start()?;
            // Untimed: Chrome's very first page load is slow and would count against site a.
            let _ = fast_lcp(urls_a[0], &chrome);
            Box::new(move |url| fast_lcp(url, &chrome))
        }
        Mode::Lighthouse => {
            let chrome = Chrome::start()?;
            Box::new(move |url| lighthouse_lcp(url, &chrome))
        }
    };
    let mut table = String::from(
        "| url | site a | site b | difference | percentage |\n|---|---|---|---|---|\n",
    );
    print!("{table}");
    let mut stats = String::new();
    let (first_a, first_b) = (urls_a[0], urls_b[0]);
    for (a, b) in urls_a.into_iter().zip(urls_b) {
        let label = if path(a) == path(b) {
            path(a).to_string()
        } else {
            format!("{} → {}", path(a), path(b))
        };
        let [values_a, values_b] = compare(a, b, &measure, runs);
        let line = row(&label, values_a.first().copied(), values_b.first().copied());
        print!("{line}");
        table += &line;
        // Saved after every page so an interrupted run keeps its rows.
        for (site, values) in [("a", &values_a), ("b", &values_b)] {
            if values.len() > 1 {
                if stats.is_empty() {
                    stats += "| url | site | requests | transferred | resources | finish | DOMContentLoaded | load |\n|---|---|---|---|---|---|---|---|\n";
                }
                stats += &stats_row(&label, site, &values[1..]);
            }
        }
        if values_a.len() > 1 && values_b.len() > 1 {
            let diff: Vec<f64> = values_a.iter().zip(&values_b).map(|(a, b)| b - a).collect();
            stats += &stats_row(&label, "difference", &diff[1..]);
        }
        fs::write("results.md", format!("{table}\n{stats}").trim_end().to_owned() + "\n")?;
        fs::write("results.html", to_html(&table, &stats, first_a, first_b))?;
    }
    if !stats.is_empty() {
        print!("\n{stats}");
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
        assert_eq!(parse(""), Ok((Mode::Html, 1)));
        assert_eq!(parse("--fast"), Ok((Mode::Fast, 1)));
        assert_eq!(parse("--runs 5 --lighthouse"), Ok((Mode::Lighthouse, 5)));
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
    fn renders_html() {
        let table = "| url | difference |\n|---|---|\n| /x?a=1&b=<i> | +10ms |\n| /y | -5ms |\n";
        let html = to_html(table, "", "https://a.com/x", "https://b.com");
        assert!(html.contains("Site a: https://a.com<br>Site b: https://b.com<br>"));
        assert!(html.contains("<tr><th scope=col>url</th><th scope=col>difference</th></tr>"));
        assert!(html.contains("<td>/x?a=1&amp;b=&lt;i></td><td class=slower>+10ms</td>"));
        assert!(html.contains("<td>/y</td><td class=faster>-5ms</td>"));
        assert!(!html.contains("---"));

        let stats = html_table("| url | site |\n|---|---|\n| /x | b |\n| /x | difference |\n");
        assert!(stats.contains("<tr><td>/x</td><td>b</td></tr>"));
        assert!(stats.contains("<tr class=difference><td>/x</td><td>difference</td></tr>"));
    }

    #[test]
    fn formats_stats_like_devtools() {
        assert_eq!(
            stats_row("/x", "a", &[34.0, 342_000.0, 4_800_000.0, 1490.0, 387.0, 429.0]),
            "| /x | a | 34 | 342 kB | 4.8 MB | 1.49 s | 387 ms | 429 ms |\n"
        );
        assert_eq!(
            stats_row("/x", "difference", &[0.0, -3_600_000.0, 5_000.0, -1490.0, 12.0, -429.0]),
            "| /x | difference | +0 | -3.6 MB | +5 kB | -1.49 s | +12 ms | -429 ms |\n"
        );
    }

    #[test]
    fn formats_rows() {
        assert_eq!(row("test", Some(20.0), Some(30.0)), "| test | 20ms | 30ms | +10ms | +50% |\n");
        assert_eq!(row("test", Some(40.0), Some(30.0)), "| test | 40ms | 30ms | -10ms | -25% |\n");
        assert_eq!(row("test", None, Some(30.0)), "| test | error | 30ms | - | - |\n");
    }
}
