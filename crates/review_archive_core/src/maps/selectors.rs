//! Every assumption about Google Maps' markup, in one place.
//!
//! The page changes without notice. When a scan starts failing or fields come back
//! empty, this file is the fix: refresh the fixtures with `serve --dump-html <dir>` and a scan,
//! adjust the selectors here, and `cargo insta review` the parser snapshots.
//!
//! Where a selector can rest on something stable — an ARIA role, a `data-*` attribute,
//! a `jsaction` name — it does; the obfuscated class names are fallbacks. Each list is
//! tried in order and the first that matches wins.

/// Maps on no place: where a standby profile's account is checked.
pub const MAPS_HOME: &str = "https://www.google.com/maps?hl=en";

/// The EU consent interstitial is served from this host.
pub const CONSENT_HOST: &str = "consent.google.com";

/// Google's "unusual traffic" page. Hitting it fails the run; nothing tries to get past it.
pub const BLOCKED_PATH: &str = "/sorry/";
/// What the walk never looks at, refused by Chromium before it is fetched (URL parts): the map's
/// vector and raster tiles, satellite imagery, Street View, and 3D/terrain imagery. Never fonts,
/// scripts, styles, avatars or review photos: cards are screenshotted as evidence.
pub const BLOCKED: &[&str] = &[
	"/maps/vt", "google.com/vt", "googleapis.com/vt", "khms", "google.com/kh/", "streetviewpixels", "ggpht.com/cbk", "/maps/rt/", "kh.google.com/rt",
];

/// The notice of Google's "limited view" of Maps, which has no reviews at all. Seen 2026-09
/// for headless Chrome, and for a windowed Chrome on a fresh profile; a windowed Chrome on a
/// profile that had been served the full page before kept getting it. Nothing here tries to
/// change Google's mind — the run fails and says why. Matched against the page text: the
/// notice carries no stable attribute.
pub const LIMITED_VIEW_TEXT: &[&str] = &[
	"limited view of Google Maps",
	"affichage limité de Google",
	"eingeschränkte Ansicht von Google",
	"vista limitada de Google",
	"visualizzazione limitata di Google",
];

/// "Dismiss" on the "sign in to get the best of Google Maps" dialog, shown over the review
/// list to a fresh profile and in place of the sort menu (see [`SIGN_IN_GATE`]); it
/// swallows clicks until dismissed. Dismissing is all this does.
pub const PROMO_DISMISS: &[&str] = &[r#"[role="dialog"] button[jsaction*=".dismiss"]"#];

/// "Reject all" on the consent page. The two forms differ in a hidden `set_eom`
/// input — `true` on the reject form — which does not depend on the language.
pub const CONSENT_REJECT: &[&str] = &[
	r#"form[action*="consent.google.com/save"]:has(input[name="set_eom"][value="true"]) button"#,
	r#"button[aria-label*="Reject all" i]"#,
	r#"button[aria-label*="Tout refuser" i]"#,
	r#"button[aria-label*="Alle ablehnen" i]"#,
	r#"button[aria-label*="Rechazar todo" i]"#,
	r#"button[aria-label*="Rifiuta tutto" i]"#,
];

/// The control that opens the review list: the tab, else the review count under the rating.
/// Tab labels are `"<name> - Avis"` / `"Reviews for <name>"`, so they are matched anywhere.
pub const REVIEWS_TAB: &[&str] = &[
	r#"button[role="tab"][aria-label*="review" i]"#,
	r#"button[role="tab"][aria-label*="Avis" i]"#,
	r#"button[role="tab"][aria-label*="Rezension" i]"#,
	r#"button[role="tab"][aria-label*="Reseña" i]"#,
	r#"button[role="tab"][aria-label*="Recension" i]"#,
	r#"button[jsaction*="reviewChart.moreReviews"]"#,
];

/// The side panel's toggle while the panel is open. Its action, not its label, which is translated.
pub const PANEL_OPEN: &[&str] = &[r#"button[jsaction^="drawer.close"]"#];

/// The same toggle while the panel is collapsed.
pub const PANEL_COLLAPSED: &[&str] = &[r#"button[jsaction^="drawer.open"]"#];
/// The place's name heading: present once the place panel has rendered.
pub const PLACE_TITLE: &[&str] = &["h1.DUwDvf", r#"[role="main"] h1"#];

/// The place's panel: its overview, the header the walk reads.
pub const PLACE_PANEL: &[&str] = &[r#"[role="main"]"#];

/// The primary category under the name. Its action, not its label, which is translated.
pub const PLACE_CATEGORY: &[&str] = &[r#"button[jsaction*=".category"]"#];

/// The phone line of the overview; the number is in the item id too.
pub const PLACE_PHONE: &[&str] = &[r#"button[data-item-id^="phone:tel:"] .Io6YTe"#, r#"button[data-item-id^="phone:tel:"] .fontBodyMedium"#];

/// The website's link of the overview.
pub const PLACE_WEBSITE: &[&str] = &[r#"a[data-item-id="authority"]"#];

/// Each day's copy button in the week's hours, its `data-value` the day and its hours ("Monday, Open 24 hours").
pub const PLACE_HOURS: &str = r#"button[data-value][jsaction*="openhours"]"#;

/// The status lines under the name (its rating, category, a closed mark): read, or whether it is open is not known.
pub const PLACE_STATUS: &str = ".TIHn2 .LBgpqf";
/// Google's closed mark in [`PLACE_STATUS`], its text in the page's language.
pub const PLACE_CLOSED: &str = ".fCEvvc";
/// Within [`PLACE_CLOSED`]: a temporary closure's text is logged (`jslog`), a permanent one's is not.
pub const PLACE_CLOSED_TEMPORARILY: &str = "span[jslog]";

/// The address line of the overview. Service-area businesses hide it.
pub const PLACE_ADDRESS: &[&str] = &[r#"button[data-item-id="address"] .Io6YTe"#, r#"button[data-item-id="address"] .fontBodyMedium"#];
/// The star average under the name ("4.6 stars"). A place without reviews has none.
pub const RATING_SUMMARY: &[&str] = &[r#".F7nice [role="img"][aria-label]"#];
/// The per-star rows of the review list's histogram, labelled "5 stars, 4,377 reviews" /
/// "5 étoiles, 396 164 avis". Their sum is how many reviews the list holds.
pub const HISTOGRAM_ROW: &str = r#"table tr[role="img"][aria-label]"#;
/// The sort menu button of the review list.
pub const SORT_BUTTON: &[&str] = &[
	r#"button[data-value="Sort"]"#,
	r#"button[data-value="Trier"]"#,
	r#"button[aria-label*="Sort" i]"#,
	r#"button[aria-label*="Trier" i]"#,
	r#"button[aria-label*="Sortieren" i]"#,
	r#"button[aria-label*="Ordenar" i]"#,
	r#"button[aria-label*="Ordina" i]"#,
];

/// "Newest" in the sort menu: the second entry, whatever it is called. Scoped to the menu:
/// the topic chips under the sort button carry `data-index` too, as `role="radio"`.
pub const SORT_NEWEST: &[&str] = &[r#"[role="menuitemradio"][data-index="1"]"#, r#"#action-menu [data-index="1"]"#];

/// "Sign in" on the dialog Google opens instead of the sort menu for a signed-out browser
/// (seen 2026-09, windowed and headless alike, on every click and on Enter). Such a list
/// also stops at its first five cards, with a "See more reviews" button that opens the same
/// dialog. A walk that meets it fails: nothing here signs in.
pub const SIGN_IN_GATE: &[&str] = &[r#"[role="dialog"] button[jsaction*=".signIn"]"#];

/// The account corner's "Sign in" link: the browser is signed out of Google, and Maps
/// will show it no more than the first few reviews, unsorted. The link, not its label,
/// which is translated.
pub const SIGNED_OUT: &[&str] = &[r#"a[href^="https://accounts.google.com/ServiceLogin"]"#];

/// A review card. Inner buttons carry the same attribute, so only the outermost element
/// with it counts (the parser and the in-page scripts both apply that rule).
pub const CARD: &str = "[data-review-id]";

/// The attribute holding the review's id.
pub const CARD_ID_ATTR: &str = "data-review-id";
/// "More" on a truncated review or owner reply.
pub const EXPAND: &[&str] = &[r#"button[jsaction*="review.expandReview"]"#, r#"button[jsaction*="expandOwnerResponse"]"#, "button.w8nwRe"];

/// The reviewer's display name.
pub const AUTHOR_NAME: &[&str] = &[".d4r55", r#"[class*="d4r55"]"#];

/// The author's profile link, as `data-href` or `href`.
pub const AUTHOR_LINK: &[&str] = &[r#"[data-href*="/maps/contrib/"]"#, r#"a[href*="/maps/contrib/"]"#];
/// Star rating: an `role=img` whose `aria-label` holds the number ("5 stars", "5 étoiles").
pub const RATING_STARS: &[&str] = &[r#"span[role="img"][aria-label]"#, r#"[role="img"][aria-label]"#];
/// Hotels and some other categories print "4/5" instead of stars.
pub const RATING_TEXT: &[&str] = &[".fzvQIb"];
/// The relative date ("3 weeks ago").
pub const DATE: &[&str] = &[".rsqaWe", ".xRkPPb"];
/// The owner's response block. Everything inside it is excluded from the review itself.
pub const REPLY_BLOCK: &[&str] = &[".CDe7pd"];
/// Body text, of the review and (inside `REPLY_BLOCK`) of the reply.
pub const BODY_TEXT: &[&str] = &[".MyEned .wiI7pd", ".wiI7pd"];
/// The reply's text, inside `REPLY_BLOCK`.
pub const REPLY_TEXT: &[&str] = &[".wiI7pd", ".CDe7pd div:last-child"];
/// One element per photo tile.
pub const PHOTO: &[&str] = &["button[data-photo-index]", "button.Tya61d"];
/// The last tile of a crowded grid stands for the rest: "+ 5", labelled "5 other photos".
/// Counted as that many photos instead of one. (Whether the tile's own image is among the
/// five is not stated anywhere on the page; this reads the label literally.)
pub const PHOTO_MORE: &[&str] = &[r#"button[jsaction*="showMorePhotos"]"#];
/// The number on that tile.
pub const PHOTO_MORE_COUNT: &[&str] = &[".Tap5If"];
/// The owner's latest post, under "From the owner" on the place's overview; clicking it
/// opens the rest. Matched by its action, not its label, which is translated.
pub const OWNER_POST: &[&str] = &[r#"[jsaction*="local-post.expand"]"#];

/// The post's text, inside `OWNER_POST`.
pub const OWNER_POST_TEXT: &[&str] = &[".VpMB0"];
/// When it was posted: "6 hours ago", or a date once it is older ("16 sept. 2026").
pub const OWNER_POST_DATE: &[&str] = &[".lqMB"];
/// Where a place's page lives. `hl` sets the UI language, which decides the language
/// of the relative dates the parser reads.
pub fn place_url(place_id: &str, lang: &str) -> String {
	// Both are checked before they get here; encoding them anyway means neither can add a
	// query parameter of its own, and valid values come out as they went in.
	let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
	format!("https://www.google.com/maps/place/?q=place_id:{}&hl={}", enc(place_id), enc(lang))
}

/// In-page helpers. Selectors reach them as JSON arguments, so this file stays the only
/// place a selector is spelled.
pub mod js {
	/// `(selectors) => bool`: clicks the first element matching any selector.
	pub const CLICK_FIRST: &str = r#"(sels) => {
		for (const s of sels) {
			const el = document.querySelector(s);
			if (el) { el.click(); return true; }
		}
		return false;
	}"#;

	/// `(texts) => bool`: whether the page text contains any of them.
	pub const HAS_TEXT: &str = r#"(texts) => {
		const body = (document.body && document.body.innerText || "").replace(/\u00a0/g, " ");
		return texts.some(t => body.includes(t));
	}"#;

	/// `(sels) => html`: the outer HTML of the first match, "" without one.
	pub const FIRST_HTML: &str = r#"(sels) => {
		for (const s of sels) {
			const el = document.querySelector(s);
			if (el) return el.outerHTML;
		}
		return "";
	}"#;

	/// `(selectors) => bool`: whether any selector matches.
	pub const ANY: &str = r#"(sels) => sels.some(s => document.querySelector(s))"#;

	/// `(sel) => [label]`: the `aria-label` of every element matching `sel`, in order.
	pub const LABELS: &str = r#"(sel) => Array.from(document.querySelectorAll(sel), el => el.getAttribute("aria-label") || "")"#;

	/// `([cardSel, idAttr]) => id`: the id of the first card, "" without one.
	pub const FIRST_CARD_ID: &str = r#"([cardSel, idAttr]) => {
		const el = document.querySelector(cardSel);
		return (el && el.getAttribute(idAttr)) || "";
	}"#;

	/// `([cardSel, expandSels]) => n`: clicks every "More" inside a card; returns how many.
	pub const EXPAND_ALL: &str = r#"([cardSel, expandSels]) => {
		let n = 0;
		for (const s of expandSels) {
			for (const b of document.querySelectorAll(s)) {
				if (!b.closest(cardSel)) continue;
				if (b.getAttribute("aria-expanded") === "true") continue;
				b.click(); n++;
			}
		}
		return n;
	}"#;

	/// `(cardSel) => html`: the outer HTML of the outermost cards, in order — what the parser reads,
	/// and what `--dump-html` saves as a fixture. Cards already read are spacers by now (`RELEASE`).
	pub const CARDS_HTML: &str = r#"(cardSel) => {
		const out = [];
		for (const el of document.querySelectorAll(cardSel)) {
			if (el.parentElement && el.parentElement.closest(cardSel)) continue;
			out.push(el.outerHTML);
		}
		return out.join("\n");
	}"#;

	/// `(cardSel) => bool`: scrolls the nearest scrollable ancestor of the cards (or of `RELEASE`'s
	/// spacers, when every card on the page was read) to its end.
	pub const SCROLL_FEED: &str = r#"(cardSel) => {
		const cards = document.querySelectorAll(cardSel + ", [data-ra-read]");
		if (!cards.length) return false;
		let el = cards[cards.length - 1].parentElement;
		while (el && !(el.scrollHeight > el.clientHeight && /(auto|scroll)/.test(getComputedStyle(el).overflowY))) {
			el = el.parentElement;
		}
		if (!el) return false;
		el.scrollTop = el.scrollHeight;
		return true;
	}"#;

	/// `([cardSel, idAttr, id]) => bool`: tags the outermost card with this id for a screenshot, and centres it in the feed
	/// (`SCROLL_FEED`'s scroller). Only `scrollTop` is written: a sideways scroll shifts the shot (#36).
	pub const MARK_CARD: &str = r#"([cardSel, idAttr, id]) => {
		for (const el of document.querySelectorAll("[data-ra-capture]")) el.removeAttribute("data-ra-capture");
		for (const el of document.querySelectorAll(cardSel)) {
			if (el.getAttribute(idAttr) !== id) continue;
			if (el.parentElement && el.parentElement.closest(cardSel)) continue;
			el.setAttribute("data-ra-capture", "1");
			let feed = el.parentElement;
			while (feed && !(feed.scrollHeight > feed.clientHeight && /(auto|scroll)/.test(getComputedStyle(feed).overflowY))) {
				feed = feed.parentElement;
			}
			if (feed) {
				const r = el.getBoundingClientRect(), f = feed.getBoundingClientRect();
				feed.scrollTop += r.top + r.height / 2 - (f.top + f.height / 2);
			}
			return true;
		}
		return false;
	}"#;

	/// `([cardSel, idAttr, ids]) => void`: replaces the outermost cards with these ids by empty
	/// spacers of their height, so the renderer drops their DOM and the feed's scroll height holds.
	pub const RELEASE: &str = r#"([cardSel, idAttr, ids]) => {
		const want = new Set(ids);
		for (const el of document.querySelectorAll(cardSel)) {
			if (!want.has(el.getAttribute(idAttr))) continue;
			if (el.parentElement && el.parentElement.closest(cardSel)) continue;
			const spacer = document.createElement("div");
			spacer.setAttribute("data-ra-read", "");
			spacer.style.height = el.getBoundingClientRect().height + "px";
			el.replaceWith(spacer);
		}
	}"#;

	/// `() => [used, limit]`: the page's JS heap in bytes (Chromium's `performance.memory`).
	pub const JS_HEAP: &str = "() => [performance.memory.usedJSHeapSize, performance.memory.jsHeapSizeLimit]";

	/// The card `MARK_CARD` tagged.
	pub const MARKED_CARD: &str = r#"[data-ra-capture="1"]"#;
}
