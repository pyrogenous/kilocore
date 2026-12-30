//! Summary statistics.

use serde::Serialize;

/// Every field is NaN (JSON `null`) without data.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Summary {
    pub min: f64,
    pub mean: f64,
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
    pub max: f64,
    pub stdev: f64,
}

/// Linear interpolation between closest ranks; `sorted` must be sorted.
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let k = (sorted.len() - 1) as f64 * p / 100.0;
    let (lo, hi) = (k.floor() as usize, k.ceil() as usize);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (k - lo as f64)
}

pub fn describe(data: &[f64]) -> Summary {
    let mut s = data.to_vec();
    s.sort_unstable_by(f64::total_cmp);
    let n = s.len() as f64;
    let mean = s.iter().sum::<f64>() / n;
    let stdev = if s.len() > 1 {
        (s.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt()
    } else {
        0.0
    };
    Summary {
        min: percentile(&s, 0.0),
        mean,
        p50: percentile(&s, 50.0),
        p90: percentile(&s, 90.0),
        p99: percentile(&s, 99.0),
        max: percentile(&s, 100.0),
        stdev,
    }
}

/// Fixed decimals with thousands separators; `-` for NaN.
pub fn fmt(v: f64, digits: usize) -> String {
    if !v.is_finite() {
        return "-".into();
    }
    let s = format!("{:.digits$}", v.abs());
    let (int, frac) = s.split_once('.').map_or((&s[..], ""), |(i, f)| (i, f));
    let mut out = String::new();
    if v < 0.0 && s.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
        out.push('-');
    }
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries() {
        let s = describe(&[4.0, 1.0, 3.0, 2.0]);
        assert_eq!((s.min, s.mean, s.p50, s.max), (1.0, 2.5, 2.5, 4.0));
        assert!((s.stdev - 1.2909944).abs() < 1e-6);
        assert!(describe(&[]).p50.is_nan() && describe(&[]).mean.is_nan());
        assert_eq!(describe(&[7.0]).stdev, 0.0);
    }

    #[test]
    fn number_format() {
        assert_eq!(fmt(1234567.891, 2), "1,234,567.89");
        assert_eq!(fmt(999.0, 0), "999");
        assert_eq!(fmt(-1234.5, 1), "-1,234.5");
        assert_eq!(fmt(-0.001, 2), "0.00");
        assert_eq!(fmt(f64::NAN, 2), "-");
    }
}
