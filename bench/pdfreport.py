"""PDF report helpers (matplotlib only, no extra dependencies)."""

from __future__ import annotations

import json
import statistics
from datetime import datetime
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt  # noqa: E402
from matplotlib.backends.backend_pdf import PdfPages  # noqa: E402

A4 = (8.27, 11.69)
A4_LANDSCAPE = (11.69, 8.27)
ACCENT = "#2a6f97"
REPORTS_DIR = Path(__file__).resolve().parent / "reports"

plt.rcParams.update(
    {
        "font.size": 9,
        "axes.spines.top": False,
        "axes.spines.right": False,
        "axes.grid": True,
        "grid.alpha": 0.3,
        "axes.titleweight": "bold",
    }
)


def percentile(data: list[float], p: float) -> float:
    if not data:
        return float("nan")
    s = sorted(data)
    k = (len(s) - 1) * p / 100
    lo, hi = int(k), min(int(k) + 1, len(s) - 1)
    return s[lo] + (s[hi] - s[lo]) * (k - lo)


def describe(data: list[float]) -> dict[str, float]:
    if not data:
        return {k: float("nan") for k in ("min", "mean", "p50", "p90", "p99", "max", "stdev")}
    return {
        "min": min(data),
        "mean": statistics.fmean(data),
        "p50": percentile(data, 50),
        "p90": percentile(data, 90),
        "p99": percentile(data, 99),
        "max": max(data),
        "stdev": statistics.stdev(data) if len(data) > 1 else 0.0,
    }


def report_path(kind: str, out: str | None) -> Path:
    if out:
        return Path(out)
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    return REPORTS_DIR / f"{datetime.now():%Y%m%d-%H%M%S}-{kind}.pdf"


def save_json(pdf_path: Path, data: dict) -> Path:
    p = pdf_path.with_suffix(".json")
    p.write_text(json.dumps(data, indent=2, default=str))
    return p


def title_page(pdf: PdfPages, title: str, subtitle: str, info: dict[str, str]) -> None:
    fig = plt.figure(figsize=A4)
    fig.text(0.08, 0.90, title, fontsize=24, weight="bold", color=ACCENT)
    fig.text(0.08, 0.865, subtitle, fontsize=11, color="#555")
    fig.text(0.08, 0.84, datetime.now().strftime("Generated %Y-%m-%d %H:%M:%S"), fontsize=9, color="#888")
    y = 0.78
    for k, v in info.items():
        fig.text(0.08, y, k, fontsize=10, weight="bold")
        fig.text(0.30, y, str(v), fontsize=10, wrap=True)
        y -= 0.028
    pdf.savefig(fig)
    plt.close(fig)


def table_page(pdf: PdfPages, title: str, sections: list[tuple[str, list[str], list[list[str]]]]) -> None:
    """sections: (heading, column headers, rows). Sections are stacked top to bottom."""
    fig = plt.figure(figsize=A4)
    fig.text(0.08, 0.94, title, fontsize=16, weight="bold", color=ACCENT)
    row_h = 0.022
    y = 0.90
    for heading, cols, rows in sections:
        fig.text(0.08, y, heading, fontsize=11, weight="bold")
        h = row_h * (len(rows) + 1)
        ax = fig.add_axes([0.08, y - 0.012 - h, 0.84, h])
        ax.axis("off")
        first = 0.40 if len(cols) > 2 else 0.45
        widths = [first] + [(1 - first) / (len(cols) - 1)] * (len(cols) - 1)
        t = ax.table(cellText=rows, colLabels=cols, colWidths=widths, bbox=[0, 0, 1, 1], cellLoc="right")
        t.auto_set_font_size(False)
        t.set_fontsize(9)
        for (r, c), cell in t.get_celld().items():
            cell.set_edgecolor("#ddd")
            if r == 0:
                cell.set_facecolor("#eef4f8")
                cell.set_text_props(weight="bold")
            if c == 0:
                cell.set_text_props(ha="left")
                cell.PAD = 0.02
        y -= h + 0.06
    pdf.savefig(fig)
    plt.close(fig)


def fmt(v: float, digits: int = 2) -> str:
    if v != v:  # NaN
        return "-"
    return f"{v:,.{digits}f}"
