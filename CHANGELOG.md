# Changelog

## 0.14.0

Package `objectives` 0.3.4 (new fields and an automation only; existing records are untouched). Needs the platform's answers from chat and Comms' Slack connection.

- **Check in from chat.** With Objectives Settings → Remind in Chat set to Slack, the reminder to check in also goes to the owner's own Slack account with three buttons: On Track, At Risk, Off Track. A button runs Check In as them, once, within seven days, and only while they may still write the key result; the number stays where it stood. Nothing is sent to someone who has not linked their Slack account.

## 0.13.0

Connector `objectives-hr` 0.1.0 (package `objectives_hr` 0.1.0, offered where Objectives and HR are both installed). `ui/dist` rebuilt.

- **Add to a Review.** A person puts one of their own objectives (not a draft) into their own appraisal as a goal, through HR's own operation: the goal carries the objective's title and where it stands now (its progress, or its score once closed). Asking again for the same objective updates that goal and never adds a second. An appraisal the person may not read or write, or one that is not theirs, is refused; HR's own refusals (a submitted appraisal, a closed cycle) reach the person in HR's words.
- What crosses into HR is the objective's title, id and standing; a private objective's title is seen by whoever reads the appraisal, which is the owner's choice by pressing the action. Nothing of HR's is written from Objectives.

## 0.12.0

Package `objectives` 0.3.3 (new entities and fields only; existing records are untouched). `ui/dist` rebuilt.

- **An objective can support several others** (`Also Supports`, each with a weight). Progress rolls up the whole graph once per change, nearest first;
  a loop through `parent` and supports together is refused, and saves that change alignment wait for each other (a workspace lock).
- **Carry Unfinished Forward** on a closed cycle: each objective that was not Achieved continues once, as a Draft, in the cycle named, with its owner,
  people, alignment and unfinished key results, each starting where it stood. The closed cycle is never written.
- **A library of eight objective templates** and Use It: a Draft of your own, with the template's key results, made by your own rights.
- **A key result measured by its projects**: the average completion of the projects it lists, read with its owner's rights.
- **Check In** as an action on a key result (for chat and agents), by the caller's own rights.
- Home: a link to the library, and the portfolio behind each objective.

## 0.11.1

The app now says what an agent's calls are (AG-4). Closing a cycle or an objective, and changing an owner, an objective's privacy or a key result's owner, stay a person's decision; nothing leaves, moves money or is destroyed. Package `objectives` 0.3.2. No code or database change.

## 0.11.0

Package `objectives` 0.3.1 (options and descriptions only; no migration). `ui/dist` rebuilt.

- **Key results that hold a level.** Keep Above, Keep Below and Stay Within (start is the lowest value allowed, target the highest): 100% while
  the latest check-in holds the level, 0% while it does not, on the server and on the review page alike. Closing an objective grades them by that.
- **A private objective is left out of the objective above it.** Its progress no longer moves the stored progress of an open parent, which
  everyone with a role reads. Opening it brings it back in; making it private takes it out again.
- **Every action has a contract** (Start It, Close It on a cycle, Close It on an objective): effect, what is done, what is returned.

## 0.10.0

No database or interface change. Needs Ferrum 0.4.0 (apps' upkeep runs one workspace at a time, on whichever replica is free).

- **Upkeep is one workspace's.** `maintenance(k, tenant)` measures and reminds for the one workspace it is given; it no longer lists
  workspaces or checks for the package itself. The check for Metrics' connector stays: it decides how key results are measured.

## 0.9.1

Needs the same platform as 0.9.0. No database change. Interface only, `ui/dist` rebuilt with Ferrum-Frontend `06bd1a2`.

- The review page writes a key result's last check-in as the day it is stored (a workspace west of UTC saw the day
  before), and "never" in the page's language.
- The two routes to the screens apps no longer have (`apps/:app/settings`, `x/:app/:page`) are gone.
- The page starts through the frontend's `mountApp`, which keeps lists fresh for 30 seconds (Objectives said 5); the
  interface lint has no baseline file any more.

## 0.9.0

Package `objectives` 0.3.0. Needs the same platform as 0.8.0. No interface change. The `objectives` package has no
SQL of its own any more, and a database is made afresh.

- **No upgrade history in the package.** `001_cycles.sql` gave a workspace from before 0.8.0 the Default cycle holding
  its objectives, and replaced the rules its roles had from package 0.1.0 with those that leave private objectives
  out. A new workspace gets the Default cycle from the package's seed and its roles' rules from the package, and an
  objective naming no cycle falls in the default one, so the file is gone.

## 0.8.0

Package `objectives` 0.2.0 (PJ-70, and the cycles, privacy and lifecycle the audit noted):
- **Cycles** (`OkrCycle`): a name, dates and a state, Planning, Active (Start It) or Closed (Close It). Closing a cycle closes every objective in it with its score, as Close It does one, and nothing in a closed cycle changes or is added after. An objective names its cycle; one naming none falls in the default cycle. A new workspace starts with Default, active; `sql/001_cycles.sql` gives a workspace already there the same, holding every objective it has.
- **Private objectives**: `private` limits an objective, its key results and its check-ins to its owner and the people listed on it (`people`); the others stay everyone's with an Objectives role, as before. The permission rules are path rules on the package's roles (`via: owner`, `via: people.person`, `where: {private: false}`); the SQL gives a workspace's existing roles the same rules, in place of those that read everything (only where they were still as the package gave them).
- **Drafts**: an objective may start as Draft (it takes no check-ins), becomes Active, and closes only by Close It; an active one does not go back to draft, and a closed one is kept as it closed.
- **Levels**: Company, Team or Person; an objective aligns only to one of a higher level when both have one.

## 0.7.2

Rebuilt with Ferrum-Frontend 9e7190c, the design system as tuned after the landed build was reviewed. The left menu's icons are chosen so that none repeats on more than three rows and each fits its row; their drawings load beside the first page instead of inside it, so the page starts lighter; a row that scrolls sideways fades at the edge where there is more, in every browser and with reduced motion; a printed record leaves out empty fields and keeps its totals with the table; menus and popovers sit inside the page's landmarks for assistive technology; a selection bar folds what does not fit into More on a narrow screen. Nothing else changes.

## 0.7.1

The interface follows the upgraded design system, rebuilt with Ferrum-Frontend 76c4fad. Text uses the kit's type roles (nothing under 12px) and controls its height tokens; loading shows skeletons shaped like what is coming; empty, no matches, denied, offline and failed are told apart; status colours come from stored state ids. The interface check now runs the UI lint against an empty baseline. The home is rebuilt on the kit's work-home pattern: one page title, the main action as a button, queues with their counts, status at its natural width; its other own pages follow the same anatomy.

## 0.7.0

A key result measured by a certified metric (connector `objectives-metrics`) now reads the metric's value from
Metrics, for its owner and with their rights, instead of running the metric's query here. A metric composed of
others, which has no query, can now measure a key result, and one converted between currencies (Metrics 0.6.0)
measures it in its own currency, never as a sum of the amounts as they are. When Metrics has no value, a missing
exchange rate among other reasons, nothing is measured that day and Metrics' reason stays on the key result.
Whoever sets the metric must be able to read its value. tests/metrics_it.rs measures key results by a
converted metric and a composed one.

## 0.6.5

Rebuilt with Ferrum-Frontend 43d7779: the names of its models, fields and manifest in Arabic and Hindi (100 each in ui/src/locales/names, which the platform serves to every page of the workspace, so a record's labels, the launcher and the bar read in the person's language). Translated by the model, to be reviewed by native speakers.

## 0.6.4

The assistant knows what its records mean in its pages (contributes.shell.assistant): their states, what counts and where figures come from, with questions it suggests asking there.

## 0.6.3

Rebuilt with Ferrum-Frontend 389b2af: its own words carry built-in Arabic and Hindi (23 words each, ui/src/locales, translated by the model and to be reviewed by native speakers), fetched for the page's language only. The labels it keeps in objects, its dialogs, its page titles and the words it keeps in variables go through t() as well, and the names and sizes it shows as they are keep their order right to left. Its pages are drawn once their words are in, and its entry carries only the parts of the kit it uses.

## 0.6.2

Rebuilt with Ferrum-Frontend 1f5981d: an action's link, code or token shown once is kept in a dialog to copy, and on a page that reads right to left, English left untranslated keeps its own order. Its own words go through the kit's t() (24 places), so a workspace's own words for its language reach them, and Admin, Interface words lists them under it (dist/words.json).

## 0.6.1

Rebuilt with Ferrum-Frontend 8a1c2e7: a workspace's own words for its interface (Admin, Interface words) reach its pages as they load; an attachment field that holds a picture shows it; and a value another record already has is said so, where the form said the record had been changed by someone else.

## 0.6.0

- **Two more scales.** A closed objective's score is told on 1 to 5, running evenly from 1 (nothing)
  to 5 (all), or as a letter: A from 90, B from 80, C from 70, D from 60, F below (Objectives
  Settings). 0 to 100 and 0.0 to 1.0 stay. The grades (Missed, Progress Made, Achieved) keep the
  workspace's bands whatever the scale.
- **Key results graded.** Closing an objective scores and grades each of its key results, by its
  own progress, on the same scale (Score, Scored, Grade on the key result).
- **A query built, not typed.** A key result measured from the records takes its Studio query on
  Studio's builder in its form (`widget: studio_query`, which needs Ferrum with field widgets).

## 0.5.4

Rebuilt with Ferrum-Frontend 9d80f4f: right to left, its pages mirror as they read (icons that point along the line, margins and alignment by the line's start and end, arrow keys along it), and the records pages' words are in Arabic and Hindi.

## 0.5.3

Rebuilt with Ferrum-Frontend 204b713: a new record's box whose default is 1 shows ticked, as it is saved. An action's dialog says every refusal, the errors on what the action made (another record's rows) among them, and an action with parameters and a confirmation asks once.

## 0.5.2

The review page read key results and check-ins as one list: it asked for 2,000, the server pages at 500, so with more check-ins than that the progress since the day reviewed from was worked out from some of them. It now reads every page.

## 0.5.1

Rebuilt with Ferrum-Frontend b39fffb: its pages show times on a person's own clock when they chose one on their Account page, while today and due dates stay on the workspace's day.

## 0.5.0

Weights and grades (FERRUM-ECOSYSTEM-011).

- **Weight** on a key result and on an objective: how much it counts towards the objective above
  it, against the others there (1 unless set; 0 counts for nothing; never below 0). Progress rolls
  up by these weights, and the review page weighs key results the same way.
- **Objectives Settings:** the scale a closed objective's score is told on (0 to 100, or 0.0 to
  1.0), and the bands it is graded by: Progress Made from 40 and Achieved from 70 unless set.
- **Closing** keeps the score as before, and now its score on the scale ("0.65 of 1.0") and its
  grade (Missed, Progress Made or Achieved).

## 0.4.0

The review meeting's page (FERRUM-ECOSYSTEM-011).

- **Review** (`/objectives/review`, linked from the home page): each active objective, those with
  a key result Off Track or At Risk first, then the furthest behind. Each shows:
  - its progress, and its key results' progress on the day reviewed from (two weeks back unless
    chosen) against now, with the change;
  - each key result's value against its target, then and now, its confidence, and its last
    check-in on the workspace's day.
- Progress on a past day is read from the check-ins the way the server reads it: the latest by day
  on or before it, else the start.
- The home page's check-ins due go by the workspace's day.

## 0.3.1

Rebuilt with Ferrum-Frontend d350579: its pages show times on the workspace's clock, naming the zone when it is not the browser's, a draft numbered on submit is headed as a draft, and a record of an app that is not installed says so.

## 0.3.0

Key results measured by a certified metric (FERRUM-ECOSYSTEM-011, -010).

- **Objectives and Metrics** (`objectives-metrics`, package `objectives_metrics`): a connector that
  ships with Objectives and is offered where Metrics is installed. A key result may name a certified
  metric (Certified Metric) instead of a query of its own, never both. It is measured as the metric
  is defined now, with the key result's owner's rights: when saved, at each check-in, and by the
  day's upkeep.
- A metric that is no longer certified (changed back to draft, or deprecated) measures nothing.
  The day's upkeep keeps why on the key result, a check-in is refused saying so, and naming one is
  refused.
- Objectives' owners and viewers read certified metrics, to name them and see them named.
- The page marks key results measured by a certified metric, and never asks them for a check-in.

## 0.2.2

Rebuilt with Ferrum-Frontend 20d08e5: a record page reads an empty number or check as the server does, so an action whose condition needs one shows, and a workspace's settings open as their one record.

## 0.2.1

The workspace's day, not UTC's: a check-in may be dated up to the workspace's today, and the day's
measure and reminders count days where the workspace is. Its test runs in a workspace whose date is
not UTC's.

## 0.2.0

Key results measured from the records, and reminders to check in (FERRUM-ECOSYSTEM-011).

- A key result may name a Studio query of one measure, ungrouped, as a metric is defined. It is
  read with the key result's owner's rights (its objective's owner, unless someone is named), so
  saving one is refused when its owner cannot read what it counts. It is measured as it is saved,
  by itself once a day while its objective is active and in its period, and whenever someone
  checks in. Such check-ins have their value measured, not typed, and keep the confidence and note
  given. When the day's measure fails, the reason stays on the key result and the others are
  still measured.
- The owner of a key result checked in by hand is reminded in the app (`objectives.check_in`)
  once a check-in is due: every 7 days, or as set (0 for never). They are reminded again only
  when the next one is due.
- Key results show their owner and the day of their latest check-in. The tree marks those
  measured from the records and those due a check-in.
- Rebuilt with Ferrum-Frontend 7cebd29.

## 0.1.4

Rebuilt with Ferrum-Frontend ae13c69: in a workflow state that names what may change, the other fields show read-only, and the fields the state needs show required.

## 0.1.3

Rebuilt with Ferrum-Frontend daeadda: after an action runs, a record page shows what the action said it did rather than only that it is done.

## 0.1.2

Rebuilt with Ferrum-Frontend 89b7cc7: a field's label names its control for assistive technology, and a record whose title is a link shows that record's title, not its id.

## 0.1.1

From a browser walk: an objective's owner is whoever records it, unless they name someone (it was
left empty and refused).

## 0.1.0

Portfolio and objectives (FERRUM-ECOSYSTEM-011).

- Objectives aligned to their parents, within their periods.
- Key results that increase, decrease or are done, moved by their latest check-in.
- Progress as the average of an objective's key results and the objectives under it, rolled up.
- Closing with a score; closed objectives take nothing more.
- Key results linked to Projects' projects, and objectives to portfolios.
- Its own interface at `/objectives/`: the tree.
