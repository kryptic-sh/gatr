# Bring the website's page up to v0.3.0

2026-12-26

`content/gatr.html` in the `kryptic-sh.github.io` repository, live at
kryptic.sh, predates the job limits: it says that any number of jobs run at once
and knows neither the sizes, the queue nor the GPU lock.

A rewrite is on that repository's branch `wip/gatr-0.3`, written from the plan
before the code was final. Once v0.3.0 is out: check each statement against the
release and `docs/`, look at it in a browser, set gatr's `lastmod` in
`public/sitemap.xml`, land it, and check the live page.
