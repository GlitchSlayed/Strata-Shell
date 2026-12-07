# Measurements

Each cell gives the median and [minimum, maximum] of the per-run results. Relative change is the median of 100 × (Strata / GNOME − 1) across pairs. The last column counts paired runs in which Strata used less memory or time, or delivered more updates per second. The display-process scope includes Weston for Strata. See the [comparison method](README.md).

## Desktop and overview

| Workload | Metric | Strata | GNOME 51.0 | Relative change | Pairs favoring Strata |
| --- | --- | ---: | ---: | ---: | ---: |
| Desktop | Display-process PSS (MiB) | 171.89 [171.64, 172.25] | 234.28 [232.81, 240.80] | -26.6% | 8/8 |
| Desktop | Display-process CPU (%) | 0.48 [0.31, 0.69] | 0.89 [0.61, 1.47] | -42.8% | 8/8 |
| Desktop | Shell PSS (MiB) | 152.11 [151.90, 152.50] | 234.28 [232.81, 240.80] | -35.1% | 8/8 |
| One static window | Display-process PSS (MiB) | 175.85 [175.61, 176.21] | 234.33 [232.58, 240.76] | -25.0% | 8/8 |
| One static window | Display-process CPU (%) | 0.48 [0.32, 0.64] | 0.12 [0.03, 0.36] | +406.8% | 1/8 |
| One static window | Shell PSS (MiB) | 155.69 [155.48, 156.07] | 234.33 [232.58, 240.76] | -33.6% | 8/8 |
| Overview | Display-process PSS (MiB) | 180.69 [180.29, 187.78] | 234.41 [233.37, 235.98] | -22.7% | 8/8 |
| Overview | Display-process CPU (%) | 0.76 [0.29, 2.86] | 0.89 [0.51, 1.33] | -14.7% | 5/8 |
| Overview | Shell PSS (MiB) | 160.91 [160.55, 166.19] | 234.41 [233.37, 235.98] | -31.2% | 8/8 |

## Fullscreen client

| Workload | Metric | Strata | GNOME 51.0 | Relative change | Pairs favoring Strata |
| --- | --- | ---: | ---: | ---: | ---: |
| 60 × 60 patch | Display-process CPU per update (ms) | 3.20 [2.84, 3.61] | 1.82 [1.37, 2.38] | +66.6% | 0/8 |
| 60 × 60 patch | Shell CPU per update (ms) | 2.91 [2.62, 3.25] | 1.82 [1.37, 2.38] | +53.6% | 0/8 |
| 60 × 60 patch | Frame callback p95 (ms) | 14.95 [14.84, 18.51] | 15.03 [14.84, 15.14] | -0.4% | 5/8 |
| 60 × 60 patch | Acknowledged updates per second (/s) | 58.33 [53.09, 59.76] | 58.30 [54.48, 59.74] | -1.0% | 3/8 |
| Document scroll | Display-process CPU per update (ms) | 33.82 [30.56, 39.78] | 5.70 [5.48, 7.50] | +469.0% | 0/8 |
| Document scroll | Shell CPU per update (ms) | 21.37 [19.54, 25.81] | 5.70 [5.48, 7.50] | +256.2% | 0/8 |
| Document scroll | Frame callback p95 (ms) | 28.81 [25.63, 40.15] | 14.98 [14.60, 15.28] | +94.4% | 0/8 |
| Document scroll | Acknowledged updates per second (/s) | 39.22 [30.53, 42.46] | 59.52 [51.33, 59.92] | -33.8% | 0/8 |
| Full repaint | Display-process CPU per update (ms) | 58.22 [49.97, 67.22] | 8.70 [8.23, 22.57] | +566.8% | 0/8 |
| Full repaint | Shell CPU per update (ms) | 36.84 [29.96, 42.11] | 8.70 [8.23, 22.57] | +310.5% | 0/8 |
| Full repaint | Frame callback p95 (ms) | 52.34 [43.12, 83.11] | 14.77 [14.58, 35.91] | +242.0% | 0/8 |
| Full repaint | Acknowledged updates per second (/s) | 22.08 [19.10, 26.13] | 56.66 [47.03, 59.84] | -59.2% | 0/8 |
| Callback only | Display-process CPU per update (ms) | 0.40 [0.26, 0.65] | 0.26 [0.21, 0.79] | +66.2% | 2/8 |
| Callback only | Shell CPU per update (ms) | 0.40 [0.26, 0.65] | 0.26 [0.21, 0.79] | +66.2% | 2/8 |
| Callback only | Frame callback p95 (ms) | 17.01 [16.67, 18.31] | 16.86 [16.68, 17.77] | +1.6% | 1/8 |
| Callback only | Acknowledged updates per second (/s) | 59.46 [59.13, 59.72] | 60.00 [58.52, 60.02] | -0.9% | 2/8 |
