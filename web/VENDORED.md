# Vendored browser libraries

Files in `vendor/` are verbatim upstream minified builds shipped inside
`okf` so `okf serve` works fully offline. Each retains its own
license.

| File | Upstream | Version | License | Source |
| --- | --- | --- | --- | --- |
| `markdown-it.min.js` | markdown-it | 14.1.0 | MIT | https://cdn.jsdelivr.net/npm/markdown-it@14.1.0/dist/markdown-it.min.js |
| `markdown-it-anchor.min.js` | markdown-it-anchor | 9.2.0 | Unlicense | https://cdn.jsdelivr.net/npm/markdown-it-anchor@9.2.0/dist/markdownItAnchor.umd.js |
| `js-yaml.min.js` | js-yaml | 4.1.0 | MIT | https://cdn.jsdelivr.net/npm/js-yaml@4.1.0/dist/js-yaml.min.js |
| `mermaid.min.js` | mermaid | 11.12.0 | MIT | https://cdn.jsdelivr.net/npm/mermaid@11.12.0/dist/mermaid.min.js |

To upgrade: download the new minified build, replace the file, update
this table, then run `okf serve` on a bundle, open the `/.okf/` URL it
prints, and check that frontmatter, links and a Mermaid diagram render.
