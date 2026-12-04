# Theme fixtures (M7)

WordPress themes the theme converter (`crates/cms-themeconv`, E16b) is tested
against. Data only: nothing here is executed (PHP in patterns is read by the
static evaluator, `cms_themeconv::php`, never run).

| Directory | Source | Licence |
|---|---|---|
| `twentytwentyfive/` | Twenty Twenty-Five 1.5, `https://downloads.wordpress.org/theme/twentytwentyfive.zip` (sha256 `f333ce53aaa4049639298247d03480a4bd9b56fa8f0fea0440da262d7d595ba4`, fetched 2026-10-26) | GPL-2.0-or-later (theme), OFL-1.1 (fonts); see its `readme.txt` |

Trimmed to what the converter reads: `theme.json`, `style.css`, `readme.txt`,
`functions.php` (reported, never run), `templates/`, `parts/`, `patterns/`,
`styles/` and the two fonts the default style uses (Manrope, Fira Code).
`assets/images/` is left out to keep the repository small; the conversion
report lists the images patterns reference as not reused.

Twenty Twenty-One (the render-capture fixture, DoD 7.2) isn't vendored: its
capture is generated from the theme running in WordPress by
`fixtures/theme-capture/generate.sh`.
