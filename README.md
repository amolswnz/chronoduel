# chronoduel

Compares page load times between two versions of a site, for example before and after an upgrade. It loads each page on both sites and reports the difference.

## Requirements

- Rust 1.85 or later, to build
- `curl`
- For `--fast`: Google Chrome and Node.js 22 or later
- For `--lighthouse`: Google Chrome and Node.js with `npx`, which downloads Lighthouse 13 on first use

On anything other than macOS, or if Chrome is not in `/Applications`, set `CHROME_PATH` to the Chrome executable.

## Usage

1. In the directory you will run the tool from, list the pages of each site in `sitea.md` and `siteb.md`, one URL per line:

   `sitea.md`
   ```
   https://before.example.com/
   https://before.example.com/about
   ```

   `siteb.md`
   ```
   https://after.example.com/
   https://after.example.com/about
   ```

   Pages are paired by position, so both files need the same number of URLs in the same order. Bullets and markdown links also work, and lines without a URL are ignored.

2. Run it:

   ```sh
   cargo run --release -- --fast --runs 5
   ```

3. Open `results.html`, or read `results.md`. Each run overwrites both files, so copy them first if you want to keep them.

## Options

| option | what it does |
|---|---|
| (none) | Time to download the HTML only, using `curl` |
| `--fast` | Largest Contentful Paint (LCP) in headless Chrome, without throttling, plus network stats |
| `--lighthouse` | LCP from Lighthouse's desktop preset; slower to run |
| `--runs N` | Measures each page N times and reports the median (default 1) |
| `--version` | Prints the version, set in `Cargo.toml`, and exits |

Use `--runs 5` or so for steadier numbers. If you pass both `--fast` and `--lighthouse`, the last one wins.

## Reading the results

| url | site a | site b | difference | percentage |
|---|---|---|---|---|
| /about | 328ms | 176ms | -152ms | -46% |

- The difference is site b minus site a: minus means site b is faster, plus means it is slower.
- `error` means the page could not be measured. The reason is printed in the terminal.
- `--fast` adds a second table with requests, transferred, resources, finish, DOMContentLoaded and load for each page, like the summary in Chrome DevTools' Network tab.

Each page is requested once untimed before measuring, so a cold server cache does not skew the result.

## Tests

```sh
cargo test
```
