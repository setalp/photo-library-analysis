# Engine contracts

This directory holds prompts, schemas, and model pins used by the Rust engine and
local workers. CLI examples are in [Workflow](../docs/workflow.md); transaction
and module boundaries are in [Architecture](../docs/architecture.md).

| Contract | Files and implementation |
| --- | --- |
| Visual observation | [Prompt](observation.prompt.txt), [schema](observation.schema.json), [`grounding.rs`](../src/grounding.rs). |
| Context observation | [Prompt](context-observation-v2.prompt.txt), [schema](context-observation-v2.schema.json), [`context_observation.rs`](../src/context_observation.rs). |
| Hypothesis comparison | [Prompt](hypothesis-comparison-v8.prompt.txt), [schema](hypothesis-comparison-v8.schema.json), [`comparison.rs`](../src/prediction/comparison.rs). |
| Source-text enrichment | [Prompt](source-text-enrichment-v3.prompt.txt), [schema](source-text-enrichment-v3.schema.json) (v1 and v2 for saved runs), [`enrichment.rs`](../src/prediction/enrichment.rs). |
| Relationship scene | [Prompt](relationship-scene-v1.prompt.txt), [schema](relationship-scene-v1.schema.json), [`relationship_scene.rs`](../src/prediction/relationship_scene.rs). |
| Map pack | [Format](map-pack-v1.md), [style](map-pack-v1.style.json), [`maps.rs`](../src/maps.rs). |
| Model identity | [File hashes and revision](development-model.json). |
| Cloud dossier (optional, Gemini) | [Building prompt](cloud-buildings-v1.prompt.txt), [owner prompt](cloud-owner-v1.prompt.txt), [research prompt](cloud-research-v1.prompt.txt) and its [second look](cloud-research-more-v1.prompt.txt), [dossier prompt](cloud-dossier-v1.prompt.txt), [statement prompt](cloud-statements-v1.prompt.txt), [`cloud_pack.rs`](../src/cloud_pack.rs). Built into the engine; the flow is described in [Architecture](../docs/architecture.md#optional-ai-dossier). |

## Guess-first policy

The dossier prefers a plausible best guess over an empty answer. Where this
conflicts with stricter wording further down this file, this section wins.

- Observation, setting, scene and comparison prompts ask for the most likely
  reading. Album names, captions and Google people tags from Takeout reach the
  observation, preview, follow-up and relationship-scene prompts as
  `owner_context`; the capture date with its weekday and the nearest town reach
  the same prompts as `capture_context` (left out when dates or GPS readings
  conflict). The relationship scene also receives the photo's OCR text. The
  pair-scene prompt gets neither.
- The relationship and pair scenes see each requested face outlined in yellow
  and tagged with its alias (F1, F2, ... or L and R). The worker draws the marks
  (`image_marks`) before any crop, with line and label sizes set by the crop.
  Face boxes that are empty or start outside the photo are not asked about.
  The relationship scene is cropped around the
  requested people, with room for their upper bodies and at least half of each
  side of the photo, unless that is most of the photo anyway; face boxes in its
  context are given relative to the crop.
- Two people pictured together once is enough to nominate partner, parent (both
  directions), sibling, relative, friend and colleague and to ask the model for
  one preferred role. A `nondiscriminating` fit no longer blocks that choice.
  Rules alone still never promote a role; the reader shows model guesses as
  "Possible ...".
- Relationship packets carry `library_statistics`: whole-library co-appearance
  counts, years, shared albums and tags, the names typed during review, and the
  person's rank among people pictured with the owner. These are context, not
  citable evidence rows.
- First comparison attempts use the worker's thinking profile
  (`gemma4-thought-json-v4`, 128 thought tokens; at 300 a real run's thought
  always hit the cap and looped over a few phrases for a minute, and
  `analysis_review` already carries the written reasoning).
  A thought that reaches the budget is closed and the constrained answer
  follows from it (receipt `reasoning_forced_close`). Workers without V4 use
  V2, which fails an overrun thought; the request then repeats without it.
- A comparison pass stops starting questions when one more, at the pass's
  measured pace, would end past 20 minutes (`COMPARISON_PASS_MS`) or past the
  remaining text allowance; the rest keep their source-based assessment.
  Owner-relationship questions whose lead the pair-photo or review-name guess
  will replace at publication are asked last.
- Enrichment sends a source only when one of its spans has a name-like word
  (two or more letters starting with a capital, or in a script without case)
  or a `label: value` colon; saved answers for other sources still apply.
- The worker's grammar makes the model write JSON fields in schema order. The
  engine sends each object's `properties` in the order of its `required` list
  (`worker::schema_text`), so answers are written reasoning first: comparison
  `analysis_review`, `assessments`, `preferred_candidate`, then the summary;
  enrichment `span` and `quote` before roles and offsets; observation
  `uncertainties` (always empty) last.
- The grammar allows unlimited whitespace between JSON tokens. After three
  whitespace-only tokens in a row the worker blocks whitespace for the rest of
  that answer (as MLXGuidedGeneration's `WhitespaceRunTracker` does), so a
  model stalled at an empty array cannot spend its whole output budget on
  blank lines.
- A document field keeps a subject named anywhere on the same source, and keeps
  a model-supplied label for an unlabelled value (`model_inferred_label`).
- Faces under 40 px or with aligned-crop Laplacian variance under 20 may join
  one clear face group on a 0.55 average match but never start or bridge groups.
  Both thresholds are untuned.
- Document-like images are not added outside the sample: documents are read
  by the text step from scanned text, and personal documents (identity cards
  and the like) fall in the document category, which gets no share.
- OCR lines are usable from confidence 0.5; time-of-day withholding is removed.
- A relationship the model did not settle gets a rule guess (`library-prior-v3`),
  counted over every scanned photo, not only analysed ones. In order:
  a kinship word in the name the owner typed; partner for the person pictured
  with the owner most in the years they appear together (so partners of
  different periods are each found), at least three times just the two of
  them (a quarter of their photos together) across two or more years, and
  read by the pair photos as of similar age (no partner guess without that
  reading); strong only when, since counts alone fit a sibling or a best
  friend too, they are photographed at the owner's home in the evening or at
  a weekend on five or more days or on two or more trips just the two of them
  (photos over 100 km from every home, days within two days of each other one
  trip); otherwise a rough guess;
  second parent for someone pictured just with the one likely parent at least
  three times on two or more days, who also appears with the owner, has no
  other role settled, does not fit the partner pattern and is not put at the
  owner's age by the pair photos; child (the owner is the parent; born,
  adopted or step) for someone a generation younger who is pictured with the
  owner in two or more years and either at least three times just the two of
  them or among the three people pictured with the owner most, or who is
  pictured just with the likely partner at least three times on two or more
  days; colleague or school/college connection for
  a member of a recurring group (`library-circle-v2`, below) that holds no
  family and no one a generation apart, by the owner's age when the group
  starts (5 to 22: school or college; 23 or over: colleague when the group's
  photo days fall on working days clearly more often than chance, by 1.28
  standard errors over at least six days). Without a birth date, the owner's
  median life stage in at least two pair photos of the group's years stands
  in: child or teen gives school; middle or older adult works like 23 or
  over; a young adult (college or work) decides nothing. Members
  photographed at the owner's workplace in working hours on two or more days
  make the group colleagues, unless the owner is of school age then (the
  weekday base is then the school); otherwise only a rough friend guess. Colleague when at least two independent office scenes
  and no family scenes link the pair; colleague for someone photographed at
  the owner's workplace (`gps-routine-periods-v2`) in working hours on at
  least two working days, at least a tenth of their photo days, with no
  family tie and the owner past study age if a birth date is known (a rough
  guess unless an analysed photo shows a work setting); relative ("perhaps
  your partner's parent") for someone a generation older, never younger, who
  is pictured just with the likely partner at least three
  times on two or more days, more often than just with the owner, and has no
  other role settled; relative for someone pictured mostly
  with the owner's likely parents or siblings (at least three photos, and at
  least half of their photos with named people); otherwise relative / friend
  from how often, how long and how exclusively the pair appear together.
  A friend or relative guess also says on how many days the person was
  photographed at the owner's home in the evening or at a weekend (three or
  more); home visits do not decide the role.
  Partner (with an age reading and home days or trips), second parent, child, in-law, workplace and group roles are strong: they replace a "friends"
  reading of the pair photos (posed couples and friends look alike), never a
  kinship reading, a model choice, a typed name or a stated role. The reason
  shown to the reader states the counts the guess used. A shared family name
  is not a cue: relatives often have different ones and unrelated people
  share common ones. Fewer than two separate days together (each undated photo
  counting as one) give no count-based guess, unless the owner typed a
  kinship word. All thresholds are untuned.
- Recurring groups (`library-circle-v2`): named people with at least five
  photos on three days, 80% of those days within four calendar years, linked
  when their years overlap and they share at least two photos; three or more
  linked people form a group. A group spanning more than five calendar years
  (separate groups chained by one person) is dropped, and there are no groups
  when the library's dated photos span fewer than eight years. Only groups the
  owner appears with at least once count. Each member gets one
  `library_circle` context row per photo inside the group's years, linking
  them to the owner, because the owner usually holds the camera. The rows
  support colleague, school or college connection and friend, plus the
  neutral observed connection; they are read after all other rows when
  capping a person's neighbours, and do not feed follow-up questions. Working
  days follow the weekend of the country (and, where it differs, region)
  each day's photos were taken in, as it was on that date, else the
  library's usual country; chance is that place's working days over seven.
  All thresholds are untuned.
- Typed pair scenes support only the roles they can bear (office scenes
  colleague; home routine, paired travel and celebrations partner, relative
  and friend), so each role carries its own evidence into the comparison.
- The pair-photo guess (`pair-scene-v1`) needs at least two usable answers and
  a role ahead of every other by votes; one answer or a tie leaves the library
  prior to guess. A "couple" reading in which either person reads as a baby,
  child or teen is discarded. Across a median gap of two life stages a "couple" reading,
  and across three a "siblings" reading, counts as family (the model taking a
  parent's closeness to a young child for a couple's), so a child is never
  guessed a partner from the pair photos. Age readings ("a generation
  younger/older", "the owner's age") also use the life stages the
  relationship scenes gave the owner and a named person in one photo, where
  no pair photo of it was asked; they never vote for a role. Someone older
  pictured mostly with the owner's partner or child is guessed a relative,
  not the owner's parent.
- Google Photos people tags suggest a name for a face group at review and put
  groups with the same tag first among merge suggestions. Single-face photos
  with one tag vote first, but one such photo alone must agree with the
  group's most common tag; otherwise a tag on at least two and at least half
  of the group's photos is suggested. Excluded photos do not vote.
  Tags are saved per inventory at import. A tag matching a group's typed or
  suggested name also counts as membership when ranking follow-up photos.
  Tags never name or merge a group by themselves.
- When the owner typed a name, only documents carrying every word of that
  name (accents folded, short words included) are the owner's; if none does,
  no document is guessed to be theirs, however many there are. When several
  different names carry it, the one with at least twice the documents of the
  next is guessed with the shorter spellings it contains; otherwise only the
  spellings every close name contains (the typed name, a plainer spelling)
  are. A title with a surname alone ("Mrs Morgan") guesses no document. A
  document under the name of another person named at review is never guessed
  the owner's; for an owner who typed no name, a given name alone of that
  person is enough. Only for an owner who typed no name is the documentary
  holder with the most documents (at least two and a clear lead) proposed as
  the owner (`owner_guess_most_frequent_holder`); every field carried over
  from guessed documents (every literal field, birth date, employment and
  enrolment) is worded "(probably yours)".
- A phone number belongs to a named person only when printed within six
  lines below their name (their own details); a letterhead's or issuer's
  number belongs to no one. A number under a heading that names another
  person ("Emergency Contact", "Father") belongs to no one named. On an
  identity card a bare number under the address is not a phone. An "account
  number" is a bank account only with an IBAN or a bank code (IFSC, SWIFT,
  BIC, sort code, routing number) on its own row or the row beside it, or a
  bank word there in a label ("Bank:") or a row that reads as a bank's name,
  in many languages; a bank code elsewhere on a bill or a sentence such as
  "pay at any bank" is not enough, and a sort code ("12-34-56") is never the
  account number. Off an identity card, document, tax, PAN, VAT and GST
  numbers are never the person's ID (`OFF_CARD_NUMBER_LABELS`), unless the
  label names an identity document itself ("Driving Licence No", "National
  ID Number", "Voter ID No"). Names may
  carry combining marks (a virama, vowel signs); a line in another script
  above the holder's name is the same name, not another person's.
- A partner guessed from the library's pattern needs two or more shared
  years in which both people were adults; any other partner lead without a
  typed role or name (pair photos, text comparisons) needs at least one, and
  none is guessed when the other person reads as a minor (below adult in a
  strict majority of two or more readings; an even split is not a minor).
  The owner's adult years come from the owner's birth date, else from the
  owner's life stage in the pair photos, year by year (a year with fewer
  than two readings takes the median of all shared years; with too few of
  those, it counts as adult). The other person's birth date would count
  only if the dossier held one; it never does, since other people get no
  date findings, so for them only the minor reading applies. The partner used for in-law and child guesses meets
  the same conditions and must be one the dossier names partner. A group holding someone a generation apart is
  never colleagues or classmates.
- A card holder name is never a single word (country or state codes,
  places, lone family names); initials beside a full word are a name. If the
  line just above the chosen holder line looks like a name but could not be
  accepted, no holder is chosen, never the next person's line.
- Phone, payment card and bank account numbers on business documents
  (invoices, receipts, bills, delivery notes, quotations, orders, VAT/GST
  documents; a multilingual word list, `BUSINESS_DOCUMENT_MARKERS`) belong to
  no person.
- GPS routine (`gps-routine-periods-v2`) proposes the owner's homes and
  workplaces period by period, from every located photo, not only the owner's
  analysed ones (the owner usually holds the camera). Local time is the
  camera's EXIF local time, else UTC shifted by longitude; working days follow
  the country's weekend. Trip photos are set aside when the library has a
  settled base. Fine places within 0.5 km are one place. For each calendar
  year, home is the top place by days, evening/night/weekend days counting
  twice (at least five days, and not mostly working hours), when its photo
  days span at least 45 days, or half the span of the library's dated
  photos, and fall in at least three calendar months of that year, on at
  least 15 days (fewer in proportion in a year the library covers only in
  part) or on at least a tenth of that year's camera-dated photo days
  (received pictures, screenshots and scans do not count), so a few family
  visits are not a home but the home of someone who takes few photos is. In
  a year with photos in fewer than four months, the place may instead hold
  at least a quarter of that year's dated photo days, received, screenshot
  and unlocated ones included; the months rule does not count them. One
  stay, or a holiday at one resort
  each year, does not become a home; when the top place fails, no runner-up
  becomes home. Work is
  another place within 50 km of that year's home with at least four days,
  three quarters of them 09:00-18:00 on working days. Consecutive years at
  the same place are one period; a year with too few photos to decide does
  not break it. Each period is its own map site (`routine-site-…`, placed by
  the photos of its densest spot), named from the offline map: the nearest
  named building, venue or campus within 60 m ("Near …" unless the point
  falls inside it), else a house number within 30 m, then the street within
  100 m and the locality. These sites carry no recurrence rows, so they never
  shape the owner's own sites. The finding states the days photographed
  there. Scene-based nominations compete with it.
- A short stay in a recurring region is a trip only when another region was
  the base around it (most photographed days within 90 days, outside the
  stay); gaps in ordinary home photography stay home. It is listed as a trip
  only when most of its located photos are over 30 km from that period's home
  and workplace (around a move, the homes before and after both count). With
  no home known, nothing is a trip. The owner attends a trip from an analysed
  photo of them there and, as a rough guess (`gps-trip-guess-v1`), from the
  library's located photos of it (two days or five photos), which join any
  analysed photo. A one-day visit near that period's home or workplace, or on
  a listed trip, is not listed as a place visited. A road alone never names
  a place visited. All distances are untuned.
- Dates from how busy the library is (`photo-dates-v1`), never from text.
  Screenshots and scans (scanning software or a scanner named in the camera
  fields) never count: they carry the day they were made, not taken. Nor do
  sidecar-dated photos sharing one exact instant: 20 or more on any second,
  or 5 or more on a whole quarter hour (seconds zero, minutes a multiple of
  15: midnight in any timezone), a date typed in by hand such as old prints
  all given 1 January. Other photos dated only
  by their upload sidecar (received or saved on that day) count for yearly
  dates, but not for a major event on a day where they are at least 20 and
  outnumber the camera's (an upload or scanning batch). A
  day is busy with at least four photos and three times the median photo-day
  count of the month around it. A yearly date is a month and day (a day
  either way) busy in at least five years and in more years than chance by
  three standard deviations (chance taken year by year from that year's
  busy days). It must also be busy on camera-dated photos alone in at least
  half of those years, so pictures received on the same day every year
  (holiday greetings) never make a yearly date, though a year whose photos
  were received that day still counts. Years are counted by occasion, for the
  date and for the people in it: one celebration across New Year's midnight
  is one year. A date or event cites only photos its count used, one showing
  a close person first. It is published only when it matches the owner's documented
  date of birth ("Likely birthday") or one of the owner's five most
  co-photographed named people is in its busy photos in three years ("Yearly
  date", worded as perhaps a birthday or an anniversary); otherwise it may be
  a public holiday and is dropped. A major event is a run of days each with
  fifty times the library's median photo-day count (at least 100 photos)
  with two of those five people present; at most three, largest first,
  worded only as "Major event", never as a kind of occasion. A date of birth
  with a year before 1900 or after the latest photo is dropped, and an
  unreadable one when a readable one exists. All thresholds are untuned.
- An animal association leads as a pet only with household evidence: home
  scenes with it on at least two separate occasions, or sightings spanning at
  least 90 days on at least three separate occasions. Otherwise it reads "Recurring animal
  companion". "Never at your home, mostly with one other person" applies
  only when most of the animal's photo days are located; without locations
  the owner must appear in fewer of its photos than that person.
- Capture dates: the camera's EXIF record outranks Google's sidecar instant.
  A capture instant of exactly 1970-01-01T00:00:00Z (Unix time zero, a
  clock's unset value) is left undated whatever its local day, even on a
  single photo.
  A disagreement a timezone can explain (up to 14.5 hours) keeps the camera's
  date; only a larger one, or sidecars contradicting each other with no camera
  record, leaves the photo undated. A photo dated only by its sidecar takes the
  UTC offset most of the library's cameras report (at least three photos and a
  unique leader) when that is within 150 minutes of solar time at its GPS
  longitude (wide zones and summer time; wrapping across the dateline), else the longitude's
  half-hour zone, else UTC (`date_resolution`, `atlas-date-resolution-3`).
- Numbered Takeout duplicates (`IMG_1.jpg(1).json`, truncated
  `.supplemental-met(1).json`) attach to the numbered copy `IMG_1(1).jpg`, never
  to the original their title names.
- Numeric printed dates (05/08/1990, 25-12-2001, 1.2.2020) read in the order
  of the country where the document was photographed: month first for the
  few countries that print dates so (United States, Philippines and a few
  others), day first elsewhere. A document photo without its own location
  uses the country of most of the library's located photos. The other order
  is used only when it alone gives a valid date. A year written first
  (1990.02.01) is always year, month, day. A labelled literal such as
  "जन्म तिथि/DOB: 05/08/1990" uses its one date. A literal with two dates (a
  period, issue and expiry) and years outside 1900-2060 (Bikram Sambat,
  Hijri) stay unread, as does a two-digit year written first (05/06/03).
- Evaluation applies the published guess passes and pet wording before
  scoring, and counts only supporting evidence as a finding's citations.
- A final text-only call (`profile-narrative-v5`) writes one to three short
  paragraphs from the finding lines. It is uncited prose stored in the snapshot's optional
  `narrative` field, reused while the lines are unchanged, and never blocks
  publication. Its relationship words are matched against the finding lines
  as whole words. Places are named from the offline map before it is
  written; if map work still renames a place, it is written again rather
  than dropped.

The observation and context prompt files keep their names when edited. The
observation contract digest covers their text, so a run saved under older
text refuses to resume its image step and asks for a new run. The comparison
prompt is versioned by file name (`hypothesis-comparison-v8`).

## Workspace and source identity

A run has a random 128-bit ID, an `atlas.json` marker, and `atlas.sqlite3`. The
engine rejects a nonempty directory without the marker and unsupported formats.

Archive members are identified by canonical archive path and central-directory
index. Member paths are never filesystem destinations. Media is hashed while
streaming; SHA-256 asset IDs identify exact bytes, and duplicate copies retain
all original locations. Extending inventory requires all selected ZIP parts.

Resume fingerprints cover archive size, modification time, and directory names,
lengths, and CRCs. They detect ordinary changes, not adversarial replacements
preserving those attributes. Selected originals are independently content-hashed
when extracted. Sidecars match only unambiguous exact sibling paths or titles in
the same archive directory, including across parts. Conflicts remain unresolved.
Capture, upload, and document dates stay separate; unknown offsets stay unknown.

## Worker protocol

Workers announce one JSON `ready` record, then exchange newline-delimited JSON
requests and responses. Native face/OCR boxes are normalized to the oriented
image with a top-left origin. Detection confidence does not establish identity.
The engine bounds protocol lines to 16 MiB, metadata requests to 60 seconds, and
native discovery to 90 seconds. Retiring workers closes their pipes and reaps
them; parent changes also terminate workers.

`AtlasInference` accepts single requests, batches of up to four, and token-count
envelopes. Each request has an ID, optional image path, prompt, JSON schema, and
output limit. Single and batch inference use the same greedy grammar path.
Tokens the grammar forces are fed in the same forward pass (grammar
fast-forward), unless a request sends `fast_forward: false`. Inputs are capped
at 8,192 tokens; batching groups
measured inputs within 32 tokens and canonicalizes rotating KV caches before
concatenation. Independent row failures preserve other usable outputs.

Model files and workers are content-hashed before inference. Completed attempts,
raw output, validation errors, and consumed allowances remain saved. Resuming or
refreshing a plan cannot reset a budget. Repairs run one image at a time;
transport failures retire the worker and leave untouched requests uncharged.
Limits and accounting live in [`visual.rs`](../src/visual.rs),
[`execution.rs`](../src/execution.rs), and [`verification.rs`](../src/verification.rs).

## Observations and OCR

`atlas-observation-12` separates visual descriptions from literal documentary
statements. Documents and text-dominant images must have an empty `visible` array
and cannot also be ordinary photographs. Ordinary scenes write at most three
visible details and no documentary fields: documents are read by the separate
text step, and a measured run showed neither literal fields from scenes nor
scene details past the first three fed any finding. `uncertainties` stays in the
schema for saved answers but is always empty (`maxItems: 0`): no finding, guess
or app view read it.

The model reads only what it can use from the source context: private face and
animal ids, the animal source hash and contract tag, the coordinate-space tag
(the prompt states it) and zero omission counts are left out, and animal regions
appear once, in the animal section. Crowd photos send at most ten faces
(`MAX_CONTEXT_FACES`): the owner's and named people's first, then the largest,
in detection order; the rest are counted in `face_regions_omitted`.

The photo model sees a focused sample: photos of the owner with named people
(they carried nearly every finding the photo step supported: four each for
the twelve people most often with the owner, two for the next eighteen, one
for the rest), plus a twentieth of the percentage share for dated occasions,
and never fewer than a third of the share, up to 84 photos, so there is no
jump between percentages. Personal documents (identity cards and the like)
are placed only in the document category, which gets no share, so they are
not sent to it. The sample is focused as soon as anyone named shares photos
with the owner; before that (for example, before anyone is named) the full
percentage share is kept. The
follow-up allowances (`analysis-effort-v1`) are shares of the chosen
percentage share, not of the focused sample. `observation-contract` exposes the
current dynamic grammar, prompt, and source context.

Face references must resolve to native detections; model-supplied coordinates
are rejected. Documentary fields require a value inside the quote, a literal
label or `unlabeled text`, and cited OCR matching after whitespace/case
normalization. Punctuation and script marks remain significant. A subject/value
link must occur in the same OCR region; unsupported links become `unspecified`.
Null quotes with OCR references are copied from the cited regions.

Independent literal-field extraction retains printed fields omitted by the model
without assigning a person. OCR confidence below 0.8 marks a field
`low_confidence_ocr_unverified` and adds a source-review warning. The dossier
uses OCR at 0.5 or above as an ordinary reading; lower scores stay marked
uncertain. These thresholds are not calibrated
probabilities, and OCR agreement establishes consistency rather than truth.

`atlas-text-verification-1` freezes uncertain OCR crops within the selected sample:
at most `min(64, ceil(N/5))` regions, two per image. Revised readings require exact
whitespace-normalized agreement with and without language correction, an
uncorrected score of at least 0.3, and a corrected score of at least 0.8 exceeding
the original. The status remains `crop_agreement_unverified`. Original OCR, crop
responses, geometry, and scores remain inspectable. `evidence --stage ocr` uses
revised readings; `evidence --stage original-ocr` retains originals.

## Sampling and identity review

Discovery policies freeze within a run. Temporal/source strata and approximately
5 km coverage cells are traversed deterministically. The sample is frozen after
Continue, so names chosen in review shape it. As soon as anyone named shares
photos with the owner the sample is focused: each named person's best photos
with the owner (four for the first twelve people by photos shared with the
owner, two for the next eighteen, one after; at most a third of the share),
plus a twentieth of the share for dated occasions, never fewer than a third of
the share up to 84 photos. A focused sample uses no reserve. Naming nobody
analyses the full share: a twentieth of the visual target is reserved from the
full eligible frame, and the rest is weighted recurring-person 4,
dated-occasion 2, place-period 2, animals 1, everything else 0, with a fixed
tie order; zero-weight pools and the metadata fallback fill only what remains.
Allocation reasons, coverage credits, transfers, and fallbacks are saved.
Freeze waits for candidate processing or exhausted retries.

`atlas-visual-development-4` manifests record parent-linked expansions and
`atlas-selection-basis-1` category queues. Expansion preserves earlier choices,
grows the reserve to `ceil(N/20)`, credits fixed selections once, and fills remaining
coverage deficits. Discovery pools and category queues do not grow from later
model results. Exclusions reduce active coverage without erasing history.
Exclusions and copy links are read from the run's `exclusions` and `lineage`
tables when present; no current command or app control adds them.
Unsupported/missing queues, shrinking, unreachable targets, and interrupted crop
preparation prevent expansion. Existing repair, crop, and time allowances are
cumulative; after expansion the comparison and export stages run again.

Fresh face groups use average-link cosine similarity of at least 0.45 with a
cross-group pair at 0.55 or above. Groups sharing an image cannot auto-join. These
are heuristic thresholds. Stable face IDs preserve names, owner labels, splits,
hiding, and different-person decisions. Edits are atomic and undoable; undoing
an older edit cannot erase a later rejection. Edits are accepted only while the
run waits at the review. `pilot-status --native-worker … --inference-worker …
--model …` compares the given workers and model with the run's pins (a saved
digest is reused while each file's path, size, inode and modification time
are unchanged); while they differ it reports `pins_changed: true`,
`identity_review_ready: false`, `resumable: false` and the reason in
`plan.error`, so the app closes the review and asks for a new run, and
`run-pilot` refuses without saving anything. The check is live: the matching
version reopens the review as it was. Continue requires exactly one person marked “This is
me”, or a completed face scan that found no face at all (photos that could
not be read are ignored; hidden groups still count as faces found); the app asks before such a Continue, and the
report then has no owner and says to start a new run with a larger sample. After it, `feedback`, `undo` and `animal-feedback` are refused with
`review_closed`. The same save that confirms Continue sets the run to
pending, so a run stopped right after Continue (quit, crash, app update)
resumes and is never stuck at a closed review. The review always offers
"Start a new run…", for an owner who is not among the faces found.

`suggest-people` returns at most twelve candidates above a 0.35 similarity floor;
it does not merge them. `refine-people` previews conservative automatic grouping,
and `feedback auto_group` applies a newly computed plan. Refinement cannot join
two reviewed anchors or override splits, rejections, exclusions, or hidden groups.
`merge_many` validates all selected groups before one undoable journal entry.

## Reconciliation and publication

| Request | Input | Output |
| --- | --- | --- |
| Hypothesis comparison | Up to eight candidates and sixteen typed evidence rows (eight source examples), 6,144 input tokens | One assessment per candidate citing at most three rows each way, a preferred candidate and a summary; 900-token cap. |

Citations must resolve to evidence rows in the packet, in the candidate's own
support or opposition. Citation validation alone does not establish semantic
entailment. Comparison selection cannot rewrite the evidence. Only the latest report is kept; a report from another build
is refused (`other_version`) and the app asks for a new run.

Names, identity grouping and the owner label are fixed when Continue is
confirmed; the saved report is read-only. Confirmed copy links, when a run has
any, group support without deleting observations or claiming independent
corroboration.

`atlas-publication-policy-1` withholds nothing under the guess-first policy:
descriptions that mention a time of day are published like any other reading,
and its audit record lists no withheld rows. Literal OCR/documentary fields
and saved raw responses remain unchanged. See [Evaluation](../docs/evaluation.md) for acceptance limits.
