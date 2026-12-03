# review_archive — spec

Archive of public place reviews: a WebP screenshot of every review as it first
appears, plus structured data for statistics. Google first; the source layer is a
trait so other platforms slot in later.

Replaces a person manually checking places and saving screenshots.

## Scope

In:

- Watch a list of **targets** (places) on an interval (hours, not seconds).
- On each scan: detect reviews not seen before, store their data, take a WebP
  screenshot of the review card, keep edit history, note reviews that are no
  longer listed.
- Statistics, stick rates among them, and export over what was stored.

Out — do not build, even as an option:

- Posting, editing or replying to anything; any write call to Google.
- Browser fingerprint masking, "stealth" plugins, proxies, account rotation (the
  accounts are a fixed order, moved along only when one is signed out), CAPTCHA solving. The scanner is a plain headless Chromium at a polite rate; if
  Google blocks it, the run fails and is reported.
- Automatic submission of anything to Google (appeals, reports).

## Sources

`trait ReviewSource { async fn scan(&self, target: &Target, known: &Known) -> Result<Scan> }`

### `maps` — any public place (headless browser)

- Chromium through `browser_manipulation` (Playwright protocol, patchright driver). One
  browser process, targets scanned sequentially.
- URL: `https://www.google.com/maps/place/?q=place_id:<PLACE_ID>&hl=<lang>`.
- EU consent interstitial (`consent.google.com`): click the reject-all button;
  persist the resulting cookies in the profile dir so it is not shown again.
- Each browser profile (`browser.profile_dirs`, primary first) is signed in to its own Google
  account: signed out, Maps shows a place's first few reviews only and will not sort them. That
  walk starts over on the next signed-in profile, and the account stays signed out
  (`profiles(path, signed_out_at, used_at)`) and alerted on until a person signs it in again
  (`scripts/new_google_session.py <profile dir name>`, which clears its `signed_out_at`: the
  primary goes first again). Only `signed_out` switches accounts; `blocked` and `limited_view`
  never do. An idle worker opens Maps on a standby profile unused for `browser.standby_touch`,
  to find its account signed out early. With every account signed out the walk fails
  (`signed_out`) and `serve` exits 78, for the deployment to be held until one is signed in.
- On the place's overview, read the place's name and address (`targets.name`, `targets.address`,
  every walk, so a renamed or moved place follows here; an address the place hides is cleared), and the owner's latest post under "From the owner" (text,
  date as printed); it is kept once per distinct text (`posts`), with when it was first
  and last seen. Only the latest shows there: two posts between scans keep the newer.
- Open the Reviews tab; its histogram gives the place's count and star average (`targets.rating`).
  When the count is the one the last scan read
  (`targets.listed`; ad-hoc captures do not set it) and accounted for, no gap is owed, and every review is
  completed — screenshotted, and replied to by the owner — stop there: the run lists nothing
  and judges nothing. Otherwise sort by *Newest*, scroll the feed. Stop when a full screen of
  cards is already known (cards still without a screenshot do not count, and the walk
  goes on until it has read or passed every review not completed, and until the archive's live
  reviews, the new cards read and `targets.unreachable` add up to the count), or at `max_reviews_per_scan`
  (default 200).
  First scan of a target walks the whole list (bounded by
  `max_reviews_initial`, default 2000), whatever ad-hoc captures stored before it.
- A walk cut short before reaching archived cards — by its limit, or by the page failing
  under it — records its last card (`targets.cut_after`). The next scan reads past that
  card before a screen of known cards may end it, with `max_reviews_initial` as its
  limit, so what lay below is not skipped for good. A failure after cards were read
  keeps them (the run is `partial`); a block by Google still fails the run.
- Per card (`[data-review-id]`): click *More* to expand, extract review id,
  author name, author profile URL, star rating (from `aria-label`), relative
  date text, text, owner reply, photo count; element screenshot → PNG, kept as WebP.
- Selectors live in one module with HTML fixtures under `tests/fixtures/` and
  parser tests on them — the page changes, and the fix must be one file.

### `gbp` — profiles we manage (official API)

- Google Business Profile API, `GET https://mybusiness.googleapis.com/v4/accounts/{account}/locations/{location}/reviews`
  (`pageSize=50`, paginate with `nextPageToken`; a token seen twice, or more than 1000
  pages, fails the run). `account` and `location` are numbers. OAuth2 refresh-token flow;
  `GBP_CLIENT_ID`, `GBP_CLIENT_SECRET`, `GBP_REFRESH_TOKEN` from env.
- The API gives the authoritative, complete list (id, reviewer, starRating,
  comment, createTime, updateTime, reply), so `gone` detection is exact here.
- Screenshots still come from the public Maps page: for each new API review, run
  the `maps` capture on the target's `place_id` and match the card by
  (author name, rating, normalised text prefix). Unmatched → no capture row,
  `capture_pending` stays set, retried on the next scan (Maps lags the API).
- A `gbp` target therefore needs both `gbp_account`/`gbp_location` and
  `place_id`.

### Place id resolution

A new target's place resolves through `sa_places` (the conductor's crate, which its GMBs use too): a place id, a Google Maps URL, or a share link (`maps.app.goo.gl`, `share.google`, expanded to the Maps or Search URL behind it; a Search URL's `q` is the name). From a URL, take the id it carries
(`!1s0x…:0x…` in `data=` is the place id, re-encoded). A cid alone (`?cid=`, a Search viewer's `svid`) makes an id Places details answers with the place's own; otherwise search Places API (New)
`places:searchText` for the URL's name, which the conductor buys for the person asking (its queries cache's buy; without `queries_cache` a place is added by its id alone). A place is never guessed: only
hits bearing that exact name count, and when several do, the operator adds one by its id.

## Storage

SQLite (sqlx, runtime `sqlx::query`, embedded migrations) + content-addressed
blob dir. Everything under one data dir (`/data` in the container).

- `targets(id, label, name, address, kind[maps|gbp], place_id, gbp_account, gbp_location, lang, interval_secs, enabled, created_at, cut_after)`
  — `lang` is a language tag (`fr`, `pt-BR`); anything else is refused.
  — `label` is a person's, `name` and `address` the place's (Places when added, with a key; then every walk);
  a target is shown as `label`, else `name`, else `place_id`.
- `reviews(id, target_id, source_review_id, author, author_url, rating, text, reply, published_raw, published_est, first_seen, last_seen, gone_at, content_hash, capture_pending)`
  — unique `(target_id, source_review_id)`.
  — `published_raw` is the date text `published_est` was estimated from; a later
  reading ("Edited a day ago") does not replace it.
- `review_versions(review_id, seen_at, content_hash, rating, text, reply)` — a
  row whenever `content_hash` changes; history is never overwritten.
- `posts(id, target_id, content_hash, text, published_raw, published_est, first_seen, last_seen)`
- `captures(id, review_id, captured_at, sha256, width, height, page_url, scanner_version, corrupted)`
  — `corrupted`: the card was shot shifted, its left part cut off (#36), told by its right edge
  being Maps' panel edge or map rather than the card; NULL until checked (`serve` checks the
  older ones once). It is kept, its review stays `capture_pending`, and the first capture that
  is not corrupted is the one shown.
- `runs(id, target_id, started_at, finished_at, status[ok|partial|failed], error, n_seen, n_new, n_changed, n_gone, ad_hoc, tokens)`
  — `ad_hoc` marks the runs of ad-hoc captures; `tokens` is what its walk cost (see Tokens), a failed one's too. A run a stopped process left open is
  failed ("interrupted") on the next start of `serve`.
- Places answers are not here: every one is kept in the conductor's queries cache (`sa_places`,
  the config's `queries_cache`), and bought there for the person the request is for (a relink as
  their GMB's gmail, an operator's add or capture as theirs), carrying the conductor's own
  assertion on it: details for good, a search a day; re-linking asks afresh. The archive holds no
  Places key and no Google account.
- Blobs: `<data>/blobs/<sha256[0..2]>/<sha256>.webp`, lossy (quality 80). Exif carries the provenance:
  capture time (`DateTimeOriginal`, `OffsetTimeOriginal` `+00:00`), page URL (`DocumentName`),
  target label (`ImageDescription`), source review id (`ImageUniqueID`), scanner version
  (`Software`); text as UTF-8.

`gone`: set when a review is absent from a scan that covered its position
(`gbp`: always complete; `maps`: only if the scan walked past its
`published_est`). Cleared if it reappears. Reviews and captures are never
deleted.

## Scheduling

- Per-target `interval_secs`, default `defaults.interval` (1 d), minimum `schedule.min_interval`
  (1 h), ±`schedule.jitter` (10 %). A tracked target goes by its payers' `people.interval_secs`
  instead (`PATCH /me/settings`, every place they pay for): the shortest, a payer who chose
  none counting as `defaults.interval`.
- One scan at a time; a random pause between targets, `schedule.pause_{min,max}` (5–15 s).
- Failure → `runs.status=failed` with the error, exponential backoff for that
  target (`schedule.backoff_base` doubling to `schedule.backoff_cap`: 1 h → 24 h), other targets continue —
  unless Maps cannot work (Google's block or limited view, a Chromium that cannot start or has
  no memory lease): then every Maps walk waits, and one probes on the same backoff. A scan asked
  for (a job) waits only `schedule.job_probe_gap` (30 s) after the last trip, and probes then: it
  clears the pause, or trips it again.
- A failure the code knows is a warning; one it does not is a bug, reported with its trace to
  Sentry and Discord. A place's card on the dashboard shows why its last run failed (or what
  it warned of) on hover.
- A tracked target whose members hold fewer tokens together than a walk's first screen
  costs is held, not scanned, until a balance renews or is topped up. All walks together
  spend `tokens.per_hour` at most in any hour; past it Maps closes until older runs leave
  the window, like the breaker.
- Ad-hoc captures and jobs run on the same browser but are not the target's schedule: their
  runs neither delay the next scan nor count as failures.
- A scan whose browser profile another process holds fails with that reason and records no run.

## Interfaces

CLI (`clap`):

- `review_archive serve` — scheduler + HTTP; everything the archive is asked to do is an operation of the API.
  `--dump-html <dir>` saves every walk's cards, to refresh the parser fixtures.
- `review_archive check-browser` — starts the configured Chromium as a walk does and shoots an element; the image's build runs it.
- `review_archive config …` — the config's defaults, diff, JSON Schema and Nix module.

HTTP (axum), behind the Service-Arb panel's assertion (see Auth), binds `127.0.0.1` unless
configured: `GET /health` (no auth), and the operations of [ARCHITECTURE.md § The API](ARCHITECTURE.md#the-api),
described in full by `GET /openapi.json`.

Errors are JSON (`{"error": …}`) with 400 for input the archive cannot use (a body or a
query it cannot read included), 404 for what does not exist, 429 when the job queue is
full, and a bare `internal error` for a 5xx. API requests take `http.request_timeout` at most (an export as long as it
needs) and `http.max_concurrent` are served at once; `/health` and `/openapi.json` are outside both limits.

Config: v_utils `Settings` (`--config`, else `$XDG_CONFIG_HOME/review_archive.{toml,nix,…}`;
each key also a flag, e.g. `--schedule-min-interval`) for data dir, bind address, defaults,
pacing (`[schedule]`, `[worker]`, `[http]`, `[webhooks]`, `[browser]`, `[tokens]` — only `per_hour`); every key has a default,
`review_archive config write-defaults` lists them. Secrets only from env.

### HTTP API for other services

Everything the CLI can do is reachable over HTTP, so other services drive the
archive without shelling into its container. JSON in and out; DTOs live in the
library (below) and are shared with the client crate. Each operation's request, answer and
description are in `GET /openapi.json`, derived from the route table (ev_lib `api`).

- Targets: added by place id or Maps URL (`POST /targets`); `DELETE` disables,
  archived data is never deleted.
- Jobs (one browser, one queue; on-demand jobs go ahead of scheduled scans): a scan now, or an
  ad-hoc capture of a place **without** registering a target, its results stored under an
  implicit, disabled target so nothing is lost. The queue holds `max_queued_jobs` (default 20)
  at most: past that, `429`. Asking again for a job already queued (same target, kind and
  limits) returns its id. After three jobs in a row, an overdue scheduled scan goes first.
- Events: webhooks for `review.new`, `review.changed`, `review.gone`, `review.reappeared`,
  `run.failed`. Deliveries are signed (`X-Signature: sha256=<hmac of body>`), retried with
  backoff, recorded in an outbox table so a restart does not drop them.
- A webhook URL is `http(s)`; with `[webhooks] allowed_hosts` empty it may not name a
  loopback, private, link-local, carrier-grade-NAT or otherwise local address, and a
  host name is refused at delivery when it resolves only to such addresses. A non-empty
  `allowed_hosts` is the whole list of hosts webhooks may go to (a service in the same
  cluster, say). Redirects are not followed; a delivery gets 3 s to connect and 10 s in
  all, and a receiver that cannot be reached is not held against the other hooks.

## Members

Several people track their places here. Who manages which GMB is the conductor's: a person's
gmails (a Google manager account, or an alias for one) and the GMBs (Google places) under each.
The archive keeps a mirror of them and annotates them; it adds and removes none.

- A **member** is a person: a concierge account the Service-Arb panel vouches for, kept in
  `people(id, sub UNIQUE, email, name, first_seen, interval_secs)` and found or made by `sub` on every
  request. Anyone signed in to the panel is one; what they may do beyond their own `/me` is
  their `sa:review_archive:*` permissions, granted in concierge. Rows from before people had
  ids were keyed by email: each address is a person without a `sub`, claimed by the first
  sign-in with it — only when concierge says the address is verified and no other account
  already holds it; otherwise the request is a 403 and an error is logged for an admin.
- `gmb_mirror(id, gmail_id, gmail, owner, removed, enabled, state, lang, name, address, place_id)`: the
  conductor's GBPs with a place (GMBs here; a draft is never sent), its ids, `owner` a `sub`, `enabled` its
  switch, which may govern other services too, `state` `verifying | verified | suspended`, `lang` the Maps
  language of its country (none only for a removed one). `PUT /api/conductor/gmbs` (a Conductor assertion, below), an
  `sa_core::gbp::Snapshot` (the conductor's: the GBP with its state and country, `Country::lang` the language), upserts every one
  in one transaction and never deletes; a GMB whose place changes, or one missing from the snapshot,
  is a 409 and nothing is written. Its gmail and owner may change (a transfer): its track and appeals
  go with it. A GMB the conductor removes loses its track; its appeals stay. GBP reads keep the service's one grant: a
  client adds the service's Google account as a manager of their GBP.
- `tracks(gmb_id, target_id, created_at, enabled, favorite)`, derived from the mirror: the snapshot's
  transaction gives every GMB not removed and without a track one, on the `maps` target of its place
  in its `lang` (enabled if it was not), else on a new one, named and addressed as the snapshot says.
  A GMB has one track; one that has it keeps it, wherever re-linking moved its target. Targets,
  reviews, captures and blobs stay shared, so two members on one place cost one scan and one
  capture. Scheduling stays per target, its interval its payers' (see Scheduling).
- Tracks are switched on or off, and favorited, by their member (`enabled`, on when added;
  `PATCH /me/gmbs/{gmb}/tracks/{target}`). A track is live while it is on and its GMB is verified and
  switched on at the conductor; a GMB verifying, suspended or switched off there pays for no walk and
  asks for none. A target someone tracks
  is scanned while one of its tracks is live; one nobody tracks keeps to its own `enabled`.
  Switching never touches the shared target.
- `reinstatements(gmb_id, review_id, requested_at, withdrawn_at, reinstated_at)`
  record that a member asked Google to reinstate a removed review (the archive asks
  nothing of Google). Withdrawing sets `withdrawn_at`; nothing is deleted. A scan that lists
  the review again sets `reinstated_at` in its transaction, and it returns to the
  Snapshotted column with a "reinstated after N d" badge.
- A member's board of a tracked place (`GET /me/gmbs/{gmb}/tracks/{target}/board`) has four
  columns, each by its own time:
  Snapshotted (listed, by first sighting), Suspended (gone with 5 stars, no open appeal, by
  `gone_at`), Removed (any other gone, no open appeal, by `gone_at`), Reinstating (gone, open
  appeal, by `requested_at`). The board narrows by 5-star and responded, each required or ruled
  out; a card's `non-5-star` and `responded` tags open it with that one ruled out.
- `GET /me/gmbs` answers per GMB not removed `{tracked, rating, reviews, suspended, reinstating, failing}` (`tracked`: its track is live) (the place's figures
  from its last walk; `suspended` and `reinstating` the overview's counts while its track is on;
  `failing`: its track is on and its latest finished non-ad-hoc run is `failed`, a `partial` one is not; `live_30d`: 30 UTC days to today of `{live, lost}` on the target `rating` is from, `null` on a day no finished `ok`/`partial` non-ad-hoc run collected, `live` the reviews listed at the day's end and `lost` the day's runs' gone) and `places_tracked`: what the conductor's `/gmbs` page
  tags a GMB with.

- `GET /me/stick?gmbs=` (the conductor's ids by commas, `*` or absent for all, empty for none) is the stick rate: of the
  reviews posted since their place's first `ok`/`partial` non-ad-hoc run (by the earliest their date can mean; an undated one
  is left out), the share still listed 1, 3, 7, 14, 30, 60 and 90 days after `first_seen`, Kaplan–Meier: a listed one is
  known to have stayed until the place's latest such run, and a rate nothing was watched long enough for is `null`. A review that came back
  counts as never gone, a place tracked twice once. Over all, by stars, by how many of the place's were posted the same UTC day, by the week first seen, and by GMB.

### Tokens

Every Maps walk runs on the operator's signed-in Google account, and each action is
exposure for it. Tokens price that; they are the conductor's, and the members whose places are
scanned pay.

- A walk is metered by step at the admin's prices, set at the conductor and mirrored from its
  snapshot (`mirror_prices`): opening the place, the Reviews tab, sorting (each retried click
  apart), each scroll of the feed. "More" and screenshots cost nothing. While a step has no
  price — before the first snapshot too — or a first screen (open, Reviews, sort) costs more
  than `tokens.per_hour`, no Maps walk starts: Maps is closed, and a scan asked for is refused
  (`429`) saying which; a place's card shows "no walks".
- What a member holds is their balance in the conductor's last snapshot (`mirror_balances`, by
  `sub`; none told is 0) less the equal shares (`ceil(spent / payers)`) of the charges past
  the snapshot's `charges_through` that name them, never below 0. No network is asked: a
  conductor away leaves walks going, and their charges wait in the feed.
- A scheduled scan of a target is paid by the members tracking it (a track live). Its walk may
  spend their holdings together, within what the account has left this hour
  (`tokens.per_hour`); the next scroll past that ends the walk (`WalkEnd::Budget`), recording a
  cut as a limit does — a first scan too — so the next scan goes on from there. A scan a member
  asks for (`POST /me/gmbs/{gmb}/tracks/{target}/scan`) is that member's alone, and refused
  (`429`) while they hold less than a first screen or the GMB is switched off or not verified; asked for while the same scan is already
  queued, it is that job's and its first requester pays. Places nobody tracks, the operator's
  jobs and ad-hoc captures are paid by no one and limited by the hour only.
- The run's end transaction writes what it cost to `token_charges(id, run_id, payers, spent,
  kick_back, label, at)` when it had payers and spent anything; `kick_back` when it failed or
  met a failure (`Warning::Failure`; a `Warning::Limit` is none): the conductor owes each payer
  back what they paid. A run a stopped process left open writes none. The hour still counts
  the run. Purge leaves the feed alone (no foreign key to `runs`).
- `GET /api/conductor/charges?after=&limit=` (1–500) is the feed, an `sa_core::tokens::ChargePage`
  (payers by `sub`, a UUID), ascending, `next` the page's last id. The conductor splits each charge within its balances, owes the kick-backs, and tells
  the archive the cursor in its next snapshot; a `charges_through` behind the stored one or past
  the feed is a 409.
- A place held for tokens shows "out of tokens" on its card (`held`).

### Auth

Served behind the Service-Arb panel at `sa.evinvest.ltd`: its `/api/review_archive/*` reaches
the API (the prefix stripped), and its `/mfe/review_archive/*` the bundle. Nothing else reaches
the service.

- Every authenticated request carries the panel's assertion in `x-sa-assertion` (`sa_auth`):
  an Ed25519 JWS `{aud: review_archive, sub, email, email_verified, name, permissions, method,
  path, exp}`, verified with the panel's public keys (`PANEL_ASSERTION_KEYS`). It names this
  one request — its method and path — and lives 60 s; anything else is a 401. `permissions`
  is the caller's `sa:review_archive:*` slice.
- `sa:review_archive:archive:operate` opens the archive's own routes: targets, scans,
  captures, jobs, reviews, stats, webhooks, export, and any capture's WebP.
- `/api/conductor/*` takes a Conductor assertion only (the panel itself, no user); a User or
  Source assertion is a 401. Not served under `--dev-member`.
- `/me` routes are every signed-in person's own, and `GET /captures/{sha}.webp` of the places
  their GMBs track.
- CSRF is the panel's: it checks its own header on every write before forwarding.
- `GET /dashboards` is the conductor's (an assertion naming `Principal::Conductor`), and no one
  else's: a JSON array of the dashboards in `grafana/` (written by `examples/grafana_*.py`), each with its
  `uid`, for its Grafana; strong `ETag`, `304` on `If-None-Match`.
- `GET /openapi.json` the same way, to the conductor (which pulls it) and to anyone signed in.
- `serve --dev-member <alias | permissions | none>` (loopback, outside production): every
  request is one person holding that, without the panel, for a local dashboard
  (`nix run .#dev-mfe`): the owner of a mirrored GMB, so it shows what the worker scans; with
  several, the one `--dev-as <person id>` names; before anyone has one, a made-up `dev`. Its
  balance is the mirror's: standalone, with no conductor, its places are held.
  `--no-login-check` (outside production; `nix run .#dev-mfe` passes it): no boot check of the
  Google accounts, and every one signed out fails walks without ending `serve`.

### Alerts

The conductor's Alerts own rules, audiences, chats and Telegram delivery; the archive only
publishes. Ops alerts stay on Discord.

- `alert_notes(seq, id, rule, text, photo, gmbs, created_at)`: written in the transaction of
  what they report, one per event on a target a live track names. `rule` is `review_new`,
  `review_changed`, `review_gone`, `review_reappeared` (the `review.*` events) or
  `scan_failed` (`run.failed`); `gmbs` the conductor's ids of the live tracks' GMBs; `id` the
  event's UUID. A target's first scan (`Known::initial`) publishes no `review_new`.
- The note is rendered here (`sa_alerts::Note`): "<what> · <place>", the stars, author and
  text, or the run's error; the headline bold. Reviews are public, so there is no `text_pii`;
  no buttons. A `review_gone` whose review has a capture carries it as `photo`
  (`/api/conductor/captures/<sha>.png`) and a caption cut to 1024 UTF-16 units, any other text
  to 4096, an ellipsis marking the cut.
- `review_feed(seq, review_id, gmb_id, rating, text, first_seen, gone_at, at, author)`: written in the
  transaction of a `review.new`, `review.gone` or `review.reappeared` (a first scan's too), a row
  per GMB tracking the place, the review as it is then, `at` the move's time; never pruned. A GMB's
  log (`GET /me/gmbs/{gmb}/events`) reads its moves from it. A review without stars has
  none. `GET /api/conductor/reviews?after=&limit=` (1–500) is that feed, `sa_core::feeds::ReviewPage`.
- `GET /api/conductor/gmbs/{gmb}/gone`: the reviews gone now from the place a GMB tracks, newest gone first, 100 at most
  (`sa_core::feeds::{GoneReview, GONE_MAX}`), `captured` by a corrupted capture too, each with the GMB's open appeal's
  `requested_at`; a GMB without a track is a 404. A Conductor assertion only.
- `GET /api/conductor/notifications?after=&limit=` (1–500) is the feed, ascending by `seq`,
  `next` the page's last; `GET /api/conductor/captures/{sha}.png` a recorded capture as PNG
  (which `sendPhoto` is documented for). Both take a Conductor assertion only. Notes are kept
  24 h, pruned by `serve` when idle.

### Dashboard

`crates/review_archive_web`: a dioxus microfrontend, `<mfe-review-archive-dashboard>`, its
bundle served by the binary under `/mfe/` (`mfe_dir`), which the panel forwards as
`/mfe/review_archive/`; the panel's page at `/review_archive` mounts it under its top bar
and gives it the API base (`/api/review_archive`), its sign-in and its CSRF cookie. A 401
sends the top window to the sign-in with `return_to` = the page, which comes back signed
in. Design: Figma "review_archive / dashboard", on ev_lib's `uikit`. Where it is is its URL — `/gmbs` (the
overview), `/gmbs/{id}` (a GMB's board), `/gmails/{id}`, `/settings`. The conductor's outline, beside it on
every page, is one selection of the person's GMBs, which the dashboard lists and totals, nothing else: the host
tells it on `window` as `sa:gmbs` `{ids}` (the conductor's ids; `null` every GMB, `[]` none), again on `sa:gmbs-request`,
and until then the tab waits. The tab's regex and facets narrow its selection and set it (`sa:gmbs-select` `{ids}`),
Clear restores the one they narrowed, and a selection made elsewhere clears them; so does a pick in the overview's
Grafana `gmbs` variable, which the tab steers to the selection. Adding a GMB is the conductor's home. A card names its GBP, and
its state while verifying or suspended; one under a GMB switched off at the conductor is dimmed, as one whose track is off. Standalone (`--dev-member`), the binary serves the same page at `/`, its own host, whose selection is every GMB.
The host's Grafana (the element's `grafana` attribute: its base) draws the overview and a place's
board, or the legacy UI does: the element's `ui` attribute (`grafana` or `legacy`) is the host's
default, and `?grafana=true` / `?grafana=false` on its URL overrides it for that browser tab. A host
without the `grafana` attribute has no Grafana, and the element says so.

## Library

The crate is usable without the server, inside other systems, at the low level:

- `review_archive_core` — no I/O: domain types, DTOs, reconciliation, the Maps
  card parser and selectors, relative dates. Anyone with their own browser or
  their own HTML can parse and reconcile.
- `review_archive` — the engine: `ReviewSource` trait (public, so other
  platforms plug in), `maps` and `gbp` sources, a `Browser` handle that callers
  can own or share, `Store` (SQLite + blobs), and a facade
  `Archive::open(config)` with `capture_place(..)`, `scan_target(..)`,
    `add_target(..)`, `stats(..)`, `export(..)`. Features: `maps` (the browser, and the
  `maps` and `gbp` sources), `store`.
  A caller can also run `capture_place` with no store at all and get the reviews
  and WebP bytes back in memory.
- `review_archive_server` — binary: CLI, scheduler, HTTP, webhooks. Thin over
  the facade; no logic that the library does not also expose.
- `review_archive_client` — typed async HTTP client over the same DTOs, for
  services that call a running archive instead of embedding it; builds for wasm too.
- `review_archive_web` — the dashboard, over the client.

## Repo conventions

Follow `gmaps_optimal_placement` / `aquafix`: edition 2024, nightly via
`v_flakes` (`github:valeratrades/v_flakes?ref=v1.6`), `eyre` + `color-eyre`, the
same `rustfmt.toml`, `v_flakes.github` generated workflows, container via
`v_flakes.container.implement` (mount `/data`, `healthPath = "/health"`,
`chromium` in the image) and `github.containerRelease = { }` (the image path is derived from the repo: `ghcr.io/ev-service-arb/review_archive`).
A `v*` tag is a release — do not tag.

## Tests

- Parser tests on saved Maps HTML fixtures (insta snapshots).
- Repository tests on a temp SQLite: new / changed / gone / reappeared.
- Scheduler: interval, jitter bounds, backoff.
- `gbp` client against a stub HTTP server (pagination, token refresh).
- Live scan of one real place — `#[ignore]`, run by hand.
