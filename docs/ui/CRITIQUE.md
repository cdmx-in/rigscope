# Rigscope 0.1.1: UI critique

What is still wrong or weak in the 0.1.1 interface, apart from what the UI suggestions already cover. It is about things that get in the way of using the app, so most of these are worth fixing before the visual redesign or together with it.

- **P1**: a person can't finish the task, or can't read the result.
- **P2**: the app misleads, or stays silent when it should speak.
- **P3**: polish.

**Seen** means it is visible in a screenshot. **From source** means I read it in the code and did not watch it happen. File references are to `crates/rigscope/src/` at 0.1.1.

## What was checked

Sizes are in points; the screenshots were taken at 125 % scaling.

| Checked | Not checked |
|---|---|
| 42 states at 900x600, the minimum window | 14 states at 900x600 (see below) |
| The same 42 at 1536x816 | The light theme |
| 14 states in full screen only | Other scaling levels, the pop-out sensor window |
| 14 pages with real data from one laptop | Anything that moves: hover, scrolling, timing |

**The 14 missing states matter.** The screenshot run saved them in full screen, whatever window size was asked for ([P2-7](#p2-7-the-screenshot-run-hides-the-riskiest-states)). They include every dialog, the toast, the open dropdown and all the Audit tabs except Computers. Nobody has yet looked at those at the minimum size.

## P1

### P1-1 GPU test: the Start button is off screen

**Page:** GPU test. **Size:** 900x600 in both modes (seen); 1200x720, the default window, in Stress mode (from measurements).

![GPU test at 900x600: the form ends at the resolution note and no button is visible](images/critique-gpu-900x600.png)

- At 900x600 neither "Run benchmark" nor "Start stress test" is visible. Only a thin scrollbar hints that the form continues.
- In Stress mode the button sits 703 to 735 points down. The content of the default window ends at 708, so a first-time user doesn't see it there either.
- The full-load warning and the temperature limit are below the fold too, so a person can miss both before starting.
- The verdict has the same problem. After a failed run at 900x600, the preview and six tiles come first and the bottom edge cuts through the failure message.

![GPU test after a failure: the red result card is cut by the bottom of the window](images/critique-gpu-failed-900x600.png)

**Why it matters:** it is the main action of the page, and the page looks as if it has none.

**Cause:** the buttons are the last items inside the scrolling form (`pages/gpu.rs:402-411`, `gpu.rs:660-664`). The right column draws preview, tiles, then result (`gpu.rs:668-673`).

**Fix:** Stability already solves both. It pins the warning and the Start button in a footer (`pages/stress.rs:447-454`) and shows the verdict first (`stress.rs:599`). Use the same footer and the same order here.

### P1-2 Audit: the filter disappears and the status columns are out of view

**Page:** Audit. **Size:** 900x600 (seen).

| 900x600 | 1536x816 |
|---|---|
| ![Audit at 900x600: no filter field, and the table ends at Processor](images/critique-audit-900x600.png) | ![Audit at 1536x816: filter field, Live and Problems columns visible](images/critique-audit-1536x816.png) |

- The filter field is gone. It is only drawn when more than 180 points are left beside the tabs (`pages/fleet.rs:362`).
- A filter typed in a wide window still applies after the window shrinks (`fleet.rs:397-403`). The list is then short, with nothing on screen to explain it or clear it. (From source.)
- Ctrl+F does nothing visible here, because there is no field to focus (`app.rs:680`). (From source.)
- "Live" and "Problems" are the last two columns (`fleet.rs:140-165`), so at this size they are off to the right. They are the reason to open the page.

**Why it matters:** two of the 18 sample computers have a drive warning. At the minimum size nothing on the page says so.

**Fix:** put the filter on its own line when the tabs leave no room. Move Problems and Live to directly after Computer. Add a count to the subtitle, such as "18 computers, 2 with problems".

### P1-3 Tables: the name is cut first, even while filtering by name

**Page:** Software, and every table with a long first column. **Size:** 900x600 (seen).

![Software filtered by "suite": every row reads "Sample Applicatio…"](images/critique-software-filter-900x600.png)

The filter is "suite" and 56 programs match, but every visible row reads "Sample Applicatio…". The word that matched is cut off, so the rows can't be told apart. With real data, long program names are cut in larger windows too.

**Why it matters:** the name is the only column that identifies the row.

**Cause:** `fit()` gives every column the same maximum width (`table.rs:122-142`), so a name gets no more room than a version number.

**Fix:**

- Let the first column take the spare width, and shrink the others before it.
- Highlight the matched text. When the match is in the cut part, show the end of the name rather than the start.
- Add a clear button to the filter field (`widgets.rs:453-496`).

### P1-4 Long tests: no time left, and one click throws the work away

**Page:** Stability, GPU test, Drive scan and the running strip. **Size:** all (seen).

![Stability running at 900x600: the strip and the Time tile both say 5:12](images/critique-stability-running-900x600.png)

- The strip says "5:12" and the Time tile says "5:12" again. The planned length shows only in the greyed-out form, and nowhere at all from another page.
- A drive scan shows percent, speed and elapsed time but no estimate (`pages/drives.rs:388-399`). Its strip says "Drive scan" without naming the drive (`app.rs:866`).
- Cancel acts at once (`app.rs:892-895`). Closing the window asks first (`app.rs:913-940`), but a stray click on Cancel hours into a scan ends it, and a scan can't be resumed. (From source.)
- The strip appears on every page but is not a link to the test. (From source.)

**Why it matters:** a full surface scan can take hours. "Can I leave it?" is the first question, and the app doesn't answer it.

**Fix:** show "5:12 of 15:00" with a thin progress line in the strip. `Run.planned` already has the number (`stress.rs:44`); the progress text just doesn't use it (`stress.rs:216-229`). For scans, estimate from bytes left and recent speed, and name the drive. Ask before cancelling once a test has run for a few minutes. Make the strip open the page of the test.

## P2

### P2-1 Audit: a healthy computer reads as broken

**Size:** 1536x816 (seen); the meaning is from source.

"Not reporting" appears for any computer without a live readings file (`fleet.rs:130-136`), and the README describes that file as optional. A fleet that only collects reports therefore says "Not reporting" on every row. "Stale" means the live file is over 60 seconds old. Neither meaning is explained on the page, and "1 drive warning" is plain white text like everything else.

**Fix:** show a dash, or hide the column, when no computer has live data. Say "Live 3 min ago" instead of "Stale". Give Problems a warning icon and colour, and sort those rows first.

### P2-2 Alerts: what fired is hard to find afterwards

**Size:** 900x600 (seen); the timing is from source.

![Alerts at 900x600: twelve rules fill the page and the fired alerts are below](images/critique-alerts-900x600.png)

The sample data contains three fired alerts. None is visible here, because the 12 rules are drawn first (`pages/alerts.rs:473-478`). A toast lasts 12 seconds (`app.rs:964-970`), and the sidebar entry never changes (`app.rs:779-831`). Someone who was away from the desk sees no sign that anything happened.

The most prominent button is "Test" (`alerts.rs:448`), while "Add rule" is a quiet text button (`alerts.rs:236`).

**Fix:** put Fired alerts above Rules. Show an unread count on the sidebar entry until the page is opened. Swap the emphasis of the two buttons.

### P2-3 Alert rules: the editor asks for an id that the app never shows

**Size:** full screen only (seen).

![Edit rule dialog with the field "Sensor id" containing "cpu/temp/"](images/critique-alert-rule-1920x1080.png)

A new rule needs a typed sensor id such as `cpu/temp/` (`alerts.rs:328-363`), and the Sensors page shows only names. In practice a person can edit the built-in rules but not write one.

**Fix:** replace the field with a searchable list of current sensors showing name and value. Add "Alert me about this" to each row on the Sensors page. Keep the raw id under an Advanced heading.

### P2-4 Stop temperature: set without seeing the current temperature

**Page:** Stability, GPU test. **Size:** all (seen); the range behaviour is from source.

"Stop at 100 °C" has no current reading next to it (`stress.rs:299-353`). On the laptop in the [0.1.1 test report](../windows/0.1.1-test.md) the ACPI zone that stands in for the processor reads about 97 to 99 °C, so a CPU test at the default limit would probably stop almost at once, and the page does not show that. The field also ignores values outside 40 to 120 and goes back to the old number without a message (`widgets.rs:499-520`).

**Fix:** show "Now 97 °C (sensor name)" beside the field. Warn when the limit is within about 5 °C of it. When a value is out of range, say "Between 40 and 120 °C".

### P2-5 Refresh: nothing happens on screen, and failure is silent

**Page:** Overview, Hardware, Software, System. **Size:** all (from source).

The loading state is drawn only when there is no data yet (`pages/inventory.rs:104-115`, `pages/overview.rs:170-172`). A second read shows no sign of running, and the button doesn't change (`inventory.rs:59-63`). If it fails, the old data stays and nothing is said (`app.rs:459-463`, `overview.rs:135-147`).

**Fix:** spin the refresh icon while reading. It is the most useful animation the app could add. On failure, keep the data and show "Could not refresh. Showing data from 2:30 PM."

### P2-6 Another computer's inventory looks like this PC's

**Page:** Hardware, opened from Audit. **Size:** full screen only (seen); the navigation is from source.

Selecting a computer in Audit opens Hardware with the sidebar highlighting "Hardware" under "This PC". The way out is "Back to this PC", which stays on Hardware (`inventory.rs:96-103`). There is no way back to the Audit list, so checking ten computers means reopening Audit ten times.

**Fix:** keep Audit highlighted. Show a breadcrumb, "Audit > SAMPLE-04", and return to the same row and filter.

### P2-7 The screenshot run hides the riskiest states

**Tool:** `--screenshot all`. **Size:** any (seen).

- The monitor test switches to full screen (`pages/monitor.rs:472`) and nothing switches back (`shots.rs:108-124`). Every state after it is saved at screen size. The 14 affected files are byte-identical in the 900x600 and 1536x816 sets.
- `benchmarks-running` is a picture of Overview, because `benchmarking()` doesn't set the page (`shots.rs:146-154`).

**Why it matters:** a redesign checked against these pictures would pass while its dialogs were broken at 900x600.

**Fix:** send `Fullscreen(false)` before each state and set the page in `benchmarking()`. Have the run fail when an image isn't the requested size. Until then, `every_shot_state_draws` in `ui_tests.rs:73-82` renders every state at 900x600 when `RIGSCOPE_UI_DUMP` is set to a folder. I have not run it.

### P2-8 Motion and backgrounds: limits to agree before the redesign

This is a risk in the planned work, not a fault in 0.1.1.

egui redraws the whole window for each animated frame. An endless background animation would keep the CPU and GPU busy, which in this app also changes the sensor readings and lowers the benchmark scores. Idle use is a figure the [test report](../windows/0.1.1-test.md) already tracks.

- Backgrounds: a gradient drawn once as a static mesh, with no movement.
- Transitions: 120 to 200 ms, then stop requesting frames.
- No decoration while `app.heavy` is set, or while the window is minimised or not focused.
- Follow the Windows "Animation effects" setting.
- Keep gradients off cards that hold numbers, and check the text contrast at both ends of each gradient.
- Measure idle CPU before and after, and keep it at or below the 0.1.1 figure.

## P3

| Page and size | What is wrong | Fix | Basis |
|---|---|---|---|
| Overview, Sensors, Stability; all | "See System, Access." is plain text, and the real section is called "Access and missing data" (`overview.rs:68`, `sensors.rs:251`, `stress.rs:311`). The sample data uses the short name, so the screenshots hide it. | Make it a link, and take the name from the section. | Seen, source |
| Stability, GPU test; all | Charts of finished runs still end at "now", and the middle label is rounded: "5 min ago", "3 min ago", "now" (`charts.rs:158-170`). | Use elapsed time, 0:00 to 15:00, once a run has ended. | Seen |
| GPU test; 900x600 | "Average" shows a dash while the result card just below says 92.0 fps (`gpu.rs:493-509`). | Fill the tiles from the last result. | Seen |
| Stability, GPU test; all | Zero errors is white on one page and green on the other (`stress.rs:613`, `gpu.rs:522`). | Use one rule for both. | Seen |
| Benchmarks; 900x600 | The page opens with its selected test out of view in the list (`benchmarks.rs:304-346`). | Scroll to the selected row on opening. | Seen |
| Drive scan; all | Unread blocks and progress tracks have a contrast of 1.11:1 in dark and 1.22:1 in light (`drives.rs:315`, `widgets.rs:618`), so how much is left is hard to see. | Aim for 3:1, with an outline if a lighter fill looks heavy. | Seen (dark), calculated (light) |
| Compare; all | Drive health going from Good to Caution has the same amber "Changed" as a version update (`compare.rs:189`). | Show it as a warning, at the top. | Seen |
| Compare; 900x600 | The older snapshot's label is cut after "2:30", losing AM or PM. | Shorten the date before the time. | Seen |
| Monitor test, Grid and circles; full screen | The hint box covers the bottom of the large circle being judged, until H is pressed (`monitor.rs:529-551`). | Fade it out after a few seconds; bring it back when the mouse moves. | Seen |
| All pages with export; all | "Saved" gives a path but no way to open it (`app.rs:568`). At narrow sizes the export icon looks enabled when there is nothing to export (`inventory.rs:65-69`). | Add "Show in folder". Disable the icon as the wide button already does. | Seen, source |
| Audit, Unreadable files; full screen | The reason shown is the parser's: "expected value at line 1 column 1" (`fleet.rs:236-240`). | "Not a Rigscope report", with the detail in a tooltip. | Seen |
| Sidebar; 600 high | "This PC" touches the logo and the group headings are cramped, while there is free space above Settings (`app.rs:716`). | Share the free space between the groups. | Seen |
| Sidebar; any | The icon rail starts below 900 wide (`app.rs:598`), but 900 is the minimum width (`main.rs:154`). No user has seen the rail. | If the redesign turns it on earlier, test it as a new feature. | Source |

## Suggested order

1. **P2-7**, a small fix, so that every later change can be checked at the minimum size.
2. **P1-1**, which reuses code already in Stability.
3. **P1-2 and P1-3**, both about how tables and headers use narrow width. The responsive cards need the same thinking.
4. **P1-4 and P2-5**, where animation is useful: progress and refresh.
5. The rest, along with the visual redesign, within the limits in P2-8.
