# Working on Kilocore

Rules for everyone, people and coding agents, who changes this repository.

## Benchmark every milestone and major change

A milestone or major change is finished only when it has been measured and the result is on the website. A change is major when players or server owners would notice it, or when it touches what every player costs: world generation, saving, networking, the tick loop, or memory use.

1. Commit the change first, so the report names a commit that others can look up. Close other programs, and keep the computer plugged in.
2. Run the full benchmark: startup, load and players. Run it from `tools`, with the folder of the website's source ([www-kilomc](https://github.com/pyrogenous/www-kilomc)):

   ```sh
   cargo run --release -- bench --publish ../../www-kilomc
   ```

   This writes `benchmarks/<date>-<version>/report.pdf` and `report.json` there. Publish only full runs, never parts of several runs put together.
3. Compare with the last report. Explain a result that is clearly worse, or fix it, before you publish.
4. Read the report before it goes out. The tool replaces private details, such as folders, addresses and passwords, with black bars; the hidden text is not in the files. If anything private is still visible, fix `redact` in `tools/kilotools/src/bench/server.rs` and run the benchmark again. Do not cover it by hand.
5. Commit and push the new folder in `www-kilomc`. The page `/benchmarks/` shows the newest report and lists the older ones.
6. Update the numbers in `docs/guide/performance.md`.

Reports use the template in `tools/kilotools/src/bench/pdf.rs`: portrait A4 pages, grayscale only, with the same header on every page.
