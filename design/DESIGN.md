# Estiba design spec

`mockup.html` is the visual reference. Open it in a browser. The bar above the window switches between states and is not part of the app. Where this file and the mockup disagree, this file is correct.

## Direction

The window is a dark, green-grey hold, and the only colour in it belongs to the files. Chrome stays neutral. Hue is used for two things only: the file category (the same colour on the icon in the browse columns, the size meter and the treemap tile) and destruction (one red). The cursor is an inverted bar in a light "bone" colour, in the ranger tradition, so you can find your place without any accent colour. The treemap gets all the visual weight. Everything around it is quiet.

Primary theme: **dark**, and the one this file describes. Light and high contrast are the same window in other colours (see Themes at the end).

## Colour tokens (dark)

| Token | Hex | Role |
|---|---|---|
| `chrome` | `#151A19` | Title bar background, media letterbox, code block background |
| `hold` | `#1A201F` | Column and pane background (main content), input fields |
| `deck` | `#222927` | Toolbar, rail, status bar, active tab, summary panel, dialog |
| `hover` | `#262E2C` | Row hover |
| `raised` | `#2B3331` | Buttons, active segment, icon-button hover |
| `line` | `#313A38` | Pane dividers, table header rules |
| `line-2` | `#44504D` | Control borders (inputs, buttons, notices, keycaps) |
| `meter-track` | `#2E3735` | Empty part of every meter and progress bar |
| `text` | `#DDE3E0` | Primary text |
| `text-2` | `#9AA6A2` | Secondary text: sizes, metadata, folder icons |
| `text-3` | `#6B7774` | Tertiary: column headers, rail headings, disabled rows, placeholders |
| `bone` | `#E3E8E5` | Cursor bar in the focused column, primary button, focus ring, played part of media |
| `on-bone` | `#162020` | Text and icons on `bone` |
| `on-bone-2` | `#4A5753` | Secondary text on `bone` |
| `trail` | `#33403D` | Cursor in an unfocused column (parent column), current bookmark, current drive |
| `select` | `#2A4250` | Multi-selected rows |
| `select-2` | `#3D6075` | 2px inset ring when the cursor row is also selected |
| `danger` | `#F0525A` | Marked-for-deletion glyph and size, "Delete permanently" outline button text, dialog border |
| `danger-on-bone` | `#C42F38` | Danger glyph or size inside the bone cursor bar |
| `danger-fill` | `#D7353E` | Fill of the final "Delete … permanently" button (text `#FFFFFF`) |
| `danger-wash` | `#362224` | Hover fill of the danger outline button |
| `tile-text` | `#121817` | Labels on treemap tiles |
| folder meter | `#7E8B87` | Size meter fill for folders (files use their category colour) |
| scrim | `rgba(10,13,12,0.62)` | Behind modal dialogs |

Window: 1px border `#0C100F`, radius 8px (Windows 11 rounds it; use the DWM corner preference rather than painting it if possible).

Warnings (in use, system cache, Recycle Bin overflow) are shown with the `triangle-alert` icon in `text`, not with a colour. Amber is reserved for audio.

## Treemap category palette

The same colours are used for the treemap fill, the file icon stroke in lists, the meter fill in browse rows and the legend swatches. In the light theme the icon and the meter take a deeper shade of the same hue (see Themes). Labels on tiles are `tile-text` `#121817`. Each colour gives at least 4.4:1 against it.

| Category | Hex | Extensions (initial mapping, by extension only) |
|---|---|---|
| Video | `#B48CE6` | mp4 mkv mov avi webm m2ts bk2 usm |
| Images | `#4FBFA5` | jpg jpeg png gif webp heic heif avif bmp tif psd svg lrprev, and camera raw: arw cr2 cr3 dng nef orf raf rw2 |
| Audio | `#E9A23B` | flac mp3 wav m4a ogg opus aac bank wem |
| Documents | `#6FA0F2` | pdf docx xlsx pptx odt ods odp txt md csv epub lrcat |
| Archives and disk images | `#CDB07E` | zip 7z rar tar gz cab iso img vhdx wim esd msp crate |
| Code | `#93C963` | rs ts js py c h cpp go json toml yml yaml lock ps1 asar rlib rmeta pdb o d |
| Apps | `#EB8DB8` | exe msi msix appx bat cmd |
| System and libraries | `#7D8C99` | dll sys mui cat manifest drv node |
| Other | `#A8978A` | everything else, including no extension |
| Free space | no fill | `hold` fill, 1px `line-2` border, label "Free space" + size in `text-2` |
| Not read yet (scan in progress) | stripes | `hold` with 1px `deck` vertical lines every 8px, 1px `line` border, label "Not read yet" + size |

Archives and disk images are one category on purpose: ISO, VHDX and installer caches are usually the largest single files people want to delete, and they look like archives.

## Typefaces

Both are SIL Open Font License 1.1 and can be bundled in the binary.

| Family | Weights to bundle | Use |
|---|---|---|
| Atkinson Hyperlegible Next | 400, 600 (500 and 700 optional) | All UI text |
| Atkinson Hyperlegible Mono | 400, 500 | Editable path field, code preview, scanning path, keycaps |

Why Atkinson: it was designed so that easily confused glyphs (I l 1, O 0, rn m) differ. Most of what this app shows is file names, version strings and hashes. Its zero is slashed. Turn on tabular figures (`tnum`) for every size, count, percentage and time. In the mockup, tabular figures in Next match the Mono advance width.

| Style | Size / line height | Weight | Where |
|---|---|---|---|
| Body | 13 / 18px | 400 | Row names, buttons, inputs, key-value values |
| Small | 12 / 16px | 400 | Sizes in rows, status bar, column headers, rail headings (600), table cells |
| Tile | 11 / 13px | 600 name, 400 size | Treemap tile labels, group headers (11 / 16px) |
| Keycap | 11px Mono | 500 | Key hints |
| Preview title | 15 / 20px | 600 | File or folder name at the top of the preview |
| Section title | 13px | 600 | "File types" and "Last changed" (one list, two titles: the one shown is in the text colour, the other is dimmed and clickable), "Files by size", "Largest inside" |
| Screen title | 18px (17px in dialogs) | 600 | "Choose a drive to scan", dialog titles |
| Big number | 28 / 31px, letter-spacing −0.01em | 600 | Folder size in folder preview, total in deletion list |

No uppercase labels anywhere. Sentence case everywhere.

## Spacing, radii, sizes

Spacing scale (px): 2, 4, 6, 8, 10, 12, 14, 16, 20, 24. Panes use 12px horizontal padding. The preview uses 16px top and 20px sides. Gaps between preview blocks are 14px.

| Radius | Use |
|---|---|
| 0 | Treemap tiles and groups (1px gap between tiles instead) |
| 2px | Meters, legend swatches |
| 3px | Rows, keycaps, crumbs, segment buttons |
| 4px | Buttons, inputs, media frames, code block |
| 6px | Tabs (top corners only), notices, drive list, dialog |
| 8px | Window |
| 16px | Round play button (32px circle) |

| Element | Size |
|---|---|
| Viewer row | 40px |
| Title bar | 36px. Tabs 30px tall, 120–200px wide, bottom-aligned. Window buttons 46 × 36px |
| Toolbar | 44px. Icon buttons 28 × 28px: back, forward, up and the list of folders to go to (`clock`) before the path, the bookmark star after it. Path field and filter 30px tall. Filter 210px (150px under 1200px wide) |
| Status bar | 28px |
| Browse column header | 26px, 1px `line` under it, Small text. Parent column: the folder's name in `text-3`. Current column: Name, Size, Date, Type; the one in use in `text` with a 12px arrow, the others `text-3`; at the right, three 22px icon buttons: new folder, the layout (the icon of the one in use; a press goes to the next), and the second pane |
| Browse row | 26px, 4px side margin, inner padding 4px left / 10px right, 8px gaps: mark gutter 12px, icon 16px, name (flex), meter 32 × 4px, size 64px right-aligned |
| Disk-usage tree row | 24px, 14px indent per level |
| Extension row | 24px. Files-by-size row 36px (name + folder line) |
| Deletion-list row | 44px minimum (name + note line) |
| Icons | 16px, stroke 1.75. 14px in dense tables and buttons, 12px (stroke 2) in gutters |

## Text size

The settings have three steps: 100 %, 115 % and 130 %. Every size in this document is the one at 100 %, which is what a first start wears.

A step multiplies what text needs and leaves the rest alone.

| Grows with the step | Stays as it is |
|---|---|
| Text sizes and line heights, the labels painted on the treemap included | Spacing: padding, gaps and margins |
| Icons | Borders and radii |
| What holds a line of text: rows, the title bar, the toolbar, the status bar, column headers, tabs, buttons, fields, segments, keycaps | Meters, bars and legend swatches |
| Columns of text: the date, the type, the size, the labels of the preview's facts | Pictures: thumbnails, covers, the waveform, the app mark |
| The rail at full width, the tree of disk usage, the menu, the panels and the dialogs, none of them wider than the window | The window buttons, the 52px rail, the shares and minimum widths of the panes, the height of the lists under the treemap |

- A row is one height everywhere it is used: what is drawn, a page of the keys, the scroll that keeps the cursor in view, the lines of the thumbnails and the lines of the hex view all ask `src/theme.rs` for the same value.
- The widths at which the layout changes are divided by the step, so a window gives way when its text no longer fits and not at a fixed number of pixels: at 130 % the rail becomes icons under 1560px, and a details pane drops its type under 728px.
- At 960px wide and above 100 %, the toolbar cannot hold three labelled views. The view in force keeps its label and the other two are icons. Under the treemap, the readout keeps the name, the size and the share, and a file type keeps its name and its size. In the deletion list, the panel at the right stays 340px wide and the marked list leaves out the Modified column, so the names keep their room.
- A pane too narrow for the four orders in its head, which two panes at 130 % are in that window, keeps the order in force. The others keep their keys.
- In a preview too narrow for them on one line, the volume goes under the player's buttons and the last of Open, Show in Explorer and Fill the window goes under the others. This holds at every text size.
- A list in a panel shows as many rows as the window has room for above the status bar, never fewer than three. The rows of the settings dialog share the height there is when 40px each is more than the window has.
- A change is drawn at once and kept with the settings.

## Layout

```
┌ title bar 36 ─ app mark │ tabs (folder name) │ + │        drag area        │ – □ × ┐
├ toolbar 44 ── ← → ↑ ◷ │ path breadcrumb (click or Ctrl+L to edit) │ ☆ │ filter │ Browse | Disk usage | Deletion list 113 GB ┤
├ rail 216 ─┬──────────────── mode body ───────────────────────────────────────────────┤
│ Drives     │ Browse: parent 2 : current 3.6 : preview 4.4 (flex grow)               │
│ Bookmarks  │ Disk usage: tree 520 | legend, treemap, readout, file types + largest  │
│ Recent     │ Deletion list: list (flex) | summary 340                              │
├ status 28 ─ counts, sizes, marked total ─────── C: free of total ── key hints ─────┤
```

- **Tabs live in the title bar** (Windows Terminal style). This saves a row. Empty title-bar space is the drag region. The tabs of the last run come back at start, each with its cursor and its second pane. A folder that is gone loses its tab without a notice. A folder Estiba was started with opens in a tab in front of them. Estiba started again while it runs opens no second window: the folder becomes a tab at the end, or the tab that already shows it comes to the front, in Browse, and the window comes to the front. A deletion dialog that was open is closed.
- **Updates speak up in the title bar**, left of the window buttons, and only while there is something to say: "Downloading update 43%" with a 48 × 4px meter, "Restart to update", "Update available" or "Update failed". The control is 24px tall, `raised` with a 1px `line-2` border, radius 4, Small text, a 14px icon. It is never a dialog. The app mark, or F1, opens a 340px panel under the title bar (`deck`, 1px `line-2`, radius 6, 16px padding) with the running version in Mono, the Stable / Nightly segment, one sentence of status, and the actions.
- **The path lives in the toolbar** as a breadcrumb. Each segment is a link. Clicking empty path space, Ctrl+L or Alt+D turns it into a Mono text field with the whole path selected. Enter goes there, Esc cancels.
- **The mode switch** (Browse, Disk usage, Deletion list) is a segmented control at the right of the toolbar. The deletion-list segment shows the running total in `danger` when anything is marked. It is the only place that number is always visible.
- **The rail** (216px) holds drives (name, free space, usage meter), cloud folders, bookmarks and recent folders. Under the heading "Cloud", which is only there when there is one, each folder a cloud provider keeps on this computer has a row with `cloud` and the name the provider gives it. Of the bookmarks, the ones every rail has come first, each with its own icon. The ones the user added follow, with `star` and the folder's name; on hover a row shows an 18px `x` at its right that takes it out. After them come the files the user pinned, each with the icon of its type in the colour of its type and the same `x`; a press shows the file in its folder, with the cursor on it, and does not open it. B pins the file or folder under the cursor, or takes it out, and the menu of a right click has the same as "Pin to the rail", which reads "Take out of the rail" on something already there. Under the heading "Recent" come the five folders the user stopped in last that are not bookmarks, with `clock`. A folder counts once the user has stayed in it for a second and a half, so the ones passed through on the way do not. The Recycle Bin bookmark shows its size. Under 1200px window width the rail becomes 52px: drive letters with meters, a `cloud` icon for each cloud folder, then bookmark icons only, and no recent folders, which without their names all look the same.
- **An archive** (zip, 7z, tar, tar.gz) opens as a folder with Enter, → or a double click, and its path goes on from the archive's own: the crumbs, the tab and the parent column treat the archive as one more folder, and the way up leads out of it to the folder it is in, with the cursor on it. The three layouts, the orders, the filter and the selection work as in a folder; a folder has the size of everything in it. While the archive is read the list says "Reading the archive…", and one that cannot be read says why in the same place. It is only read: the head has no new-folder and no search buttons, the menu has Open, Extract here, Select all and Invert selection, and pasting, deleting, renaming, marking and searching below say that an archive is only read. In the preview a folder lists what is in it, a text file shows its start in colour as any text does, and any other file shows its glyph, its facts and "In an archive. Extract it to open this file.", with one plain button, **Extract**. A picture does not fill the window from an archive. The status bar hints Enter, E, Backspace, Space, the filter and the layout.
- **Compress and extract** are jobs of the queue of copies, and look like one there: "Compressing 3 items to Photos", "Extracting 1 item to Downloads", with the same meter, pause and stop. Z makes one zip of what is selected, or of the cursor entry, in the folder of the pane: named after the one item, or after the folder when there are several. E on an archive unpacks it into the folder of the pane: the one thing at its top, or else a folder with the name of the archive. In an archive, E unpacks what is selected into the folder the archive is in. The menu has both under Rename and New folder, "Compress to zip" and "Extract here"; Extract here is greyed out unless everything it would take is an archive on this disk. The status bar hints "E Extract here" with the cursor on an archive, and "Z Compress to zip" with a selection. When the name is taken, the dialog of a name that is taken asks, with its second sentence for the case: "Keep both gives the new zip a number. Replace sends what is there to the Recycle Bin. Skip makes no zip." or "Keep both gives what comes out a number. Replace sends what is there to the Recycle Bin. Skip leaves it in the archive." The notice at the end names what was made: "Made photos.zip.", "Extracted photos into Downloads.", and what was left out and why.
- **The Recycle Bin** is a place to browse, opened from its row in the rail, after the bookmarks every rail has, or with Ctrl+B, which also goes back from it. The row has `trash-2`, the name and, at the right in Small `text-2`, how much the bin holds; nothing when it is empty. The pane is always the details list, whatever the layout of the folders around it: Name, "Deleted from" (the folder, in Small `text-2`, cut at the start so that its end shows), "Deleted" (date and time) and Size with its share meter. A folder has the size of everything in it. The columns drop out as in details, and Name, Deleted and Size are orders. The crumb and the tab read "Recycle Bin", there is no parent column and no way up. The preview shows the item, with "Deleted from" and "Deleted" among its facts and two buttons: **Restore** (primary) and **Delete permanently** (danger outline). The menu there has Restore, Select all, Invert selection, Delete permanently and Undo. R restores what is selected or under the cursor; an item whose place is taken stays, and the notice says how many did. Delete and Shift+Delete both open the dialog for deleting for good, with "These files leave the Recycle Bin and cannot be restored." and the paths the items were deleted from. Nothing can be pasted, made, renamed or marked there, and a picture does not fill the window.
- **The bookmark star** sits at the right of the path: a 28px icon button, `star` in `text-2`. In a folder the user bookmarked it is `raised` with the star in `text`, and a press takes the bookmark out. In a folder the rail always has, it is at 45%. Ctrl+D does the same from the keyboard.
- **The list of folders to go to** opens with Ctrl+G or the `clock` button after the up arrow: 560px, centred under the toolbar, `deck`, 1px `line-2`, radius 6. At its top is a field as tall as the filter, on `hold` with a 1px `bone` border, the `search` icon and, while it is empty, "Go to a folder: type part of its name" in `text-3`. The caret stays at the end of what is typed. Rows are 26px: the icon, the name, and the folder it is in at the right, in Small `text-3`, cut at the start so that its end shows. With nothing typed the list has the recent folders, the latest first and without the open one, then the bookmarks in the order of the rail. Typing narrows it to every folder the user has been in and every bookmark that answers: the last word has to be in the folder's name, and the ones before it in the path of the folder it is in, in the order typed. The best comes first: how well the name fits (the whole name, its start, the start of a word in it, anywhere) times how much the folder is used (its visits, counted four times within the hour, twice within the day, half within the week and a quarter after, as zoxide does; a bookmark counts as one more). The row with the cursor is a `bone` bar, as in the menu, and it is the first row after every letter. Enter or a click goes there. Delete, or the `x` a row shows on hover and under the cursor, forgets a recent folder or takes out a bookmark the user added. The arrows, Home, End and the page keys move. Backspace takes a letter back and Ctrl+Backspace a word. When nothing answers, one line in `text-3` says so. Esc or a click outside closes it.
- **The list of files found** opens with Ctrl+P or the `search` button after the clock: the same panel as the list of folders to go to, 640px wide, with up to 14 rows. While its field is empty it says "Find in" and the scanned place, the end of its path when it is long. What is typed reads as the filter of disk usage does, except that every word has to be in the name itself. At the right of the field, in Small `text-3`, is how many answered: "37 found", "37 so far" while a scan runs, and "500 of 12,340" when there are more than the 500 the list holds. A row has the icon in the colour of its type (a folder in `text-2`), the name, the folder it is in at the right in Small `text-3`, cut at the start, and the size in Small `text-2`, 64px, right-aligned. A marked one has the `trash-2` glyph after its name and its size in `danger`. A name that starts with the first word comes before one that only contains it, a short name before a long one, and with no word the largest comes first. Enter or a click shows it in its folder in Browse, turning hidden files on when it is one. With nothing scanned, the panel has one line in `text-2`, "Nothing is scanned yet, so there is nothing to look in.", and at its right "Fast scan" (plain, when the drive has a file table) and "Scan C:\" (primary, also Enter) for the drive of the open folder. When nothing answers, one line in `text-3` says so. The list is looked up again whenever the scan changes. Esc, Ctrl+P or a click outside closes it.
- **A search below the open folder** shows what it finds in place of the folder's list, in the pane with the keys, so every layout, order, filter and action of a list applies to it. Ctrl+F, or the `folder-search` button in the head of the pane, opens a 30px strip between the head and the list, with a 1px `line` under it: the `folder-search` icon, a field 22px tall on `hold` with a 1px `bone` border, then "Names" and "Contents" as two Small labels (the one in force on `raised` in `text`, the other in `text-3`), and an `x` that closes it. While the field is empty it says "Part of a name below this folder" or "Text in the files below this folder" in `text-3`. Tab goes from one to the other, Enter searches, Esc leaves things as they were. Afterwards the strip stays, with the text as plain text that a click edits again, and between it and the labels, in Small `text-3`, what there is to say: "Looking, 12,300 checked" while it runs, "The first 100,000. Narrow it to see the rest." when it stopped at that many, "3 files in the cloud not read" when a search in contents passed some by. A click on the other label searches the same text the other way. Ctrl+Shift+F, or the `list-tree` button, lists every file below the folder: the strip then has the `list-tree` icon and "Every file below this folder", and no labels. The button of what is on show is on `raised`. Both buttons are left out of a pane narrower than 330px. In a row, the name takes up to 240px and after it comes, in Small `text-3`, the folder the file is in from the folder that was searched, cut at the start; for a find in contents, the number of the line and the line, with the text that was looked for in the colour of the name and Semibold. The preview adds "Folder" to its facts. Finds arrive as the search goes and fall into the order of the list. Ctrl+Enter opens the folder of the one under the cursor with the cursor on it. F5 searches again, and so does showing or hiding hidden files. Esc drops the selection, then the filter, then the search. Going to any folder ends it, and so do a new folder and a paste, which happen in the folder itself. What is renamed or deleted from the list changes in it without a new search. An empty result says so in the middle of the pane: "No name below this folder has “report”.", "No file below this folder has “report” in it.", "There are no files below this folder.", and "Looking…" while it runs.
- **In a git repository** a row says what git says of its file with one letter, 11px in `text-2` (`on-bone-2` under the cursor), in a 10px slot after the name and before the date or the meter: `M` modified, `A` added, `?` not tracked, `!` in conflict, `I` ignored, and `•` on a folder with changes below it. The letter has no colour of its own: colour belongs to the type of a file. A tile of the thumbnail layout has it in an 18px square on `hold` at the top right, left of the cloud when both apply. The parent column and the list of a folder in the preview have the letters too. The head of a pane 400px wide or more names the branch, with the `git-branch` icon at 12px, in `text-3`, right before its buttons: "main ↑2 ↓1" when it is ahead or behind the branch it follows, and the first seven characters of the commit when no branch is checked out. The preview says it in words: a "Git" fact ("Modified", "Modified, staged", "Added", "Not tracked", "In conflict", "Ignored", "Changes inside"), and for a text file, at the end of the line under its name, "git: modified".
- **The comparison of two folders** opens with Ctrl+Shift+D, or the `arrow-left-right` button that the head of the pane with the keys has while two panes are open: a panel like the list of files found, up to 980px wide, with up to 18 rows. Its first line has the `arrow-left-right` icon, then "Both ways", "To the right" and "To the left" as three Small labels (the one in force on `raised` in `text`, the others in `text-3`), and at the right, in Small `text-3`, the count: "3 only on the left, 2 only on the right, 4 different, 120 the same", or "Looking through both folders, 12,300 checked" while it runs. Under a 1px `line`, over the two sides, the name of each folder with a 12px `folder` icon. A row has the icon in the colour of its type, the path from the compared folders with its end kept, then each side in 196px: the size in Small `text-2`, 64px, right-aligned, and the date, in `text` on the side that is newer and `text-2` otherwise. A side that lacks it is empty. Between the two, in 28px, `arrow-right` or `arrow-left` in `text` says which way it would be copied, and `minus` in `text-3` that it would not be; a click there takes the row out or puts it back. A row no copy touches says why at the right of its path in Small `text-3`: "same date, another size", "a file on one side, a folder on the other", "stays as it is", "left out". Under a 1px `line`, the foot says in Small `text-2` that what a copy takes the place of goes to the Recycle Bin, and, with `triangle-alert` in `text`, how many files are newer than what would take their place. At its right, "Mark the 3 only on the right for deletion" (plain, one way only) and "Copy 12 items, 340 MB" (primary, also Enter). Copying closes the panel and the queue takes over. Two folders with no differences get one line, "The two folders hold the same files." Tab changes the way, Space leaves a row out, M marks what only the receiving side has, F5 compares again, Esc or a click outside closes.
- **Tags** are names, and have no colour of their own: colour belongs to the type of a file. A tagged row has the `tag` icon at 12px and its tags, joined by commas, in Small `text-3` (`on-bone-2` under the cursor), after the name and before the git letter, in at most 150px. A tile of the thumbnail layout has the `tag` icon on an 18px `hold` square at the top left, right of the bin when it is marked. The preview has a "Tags" fact. T, or "Tags" in the menu of a right click, opens the list of folders to go to with other rows: the field says "Tag report.pdf: type a name" (or "Tag 3 items"), and each tag is a row with `check` when every file in hand has it, `minus` and "2 of 3 have it" at the right when some do, and nothing when none does. What is typed narrows the list, and when no tag has that exact name the first row is `plus` and "New tag “name”". Enter or a click puts the tag on, or takes it off when all had it, and the list stays open. Shift+T, or "Tags" in the rail under the Recycle Bin (the `tag` icon, and how many tags there are in Small `text-2`), lists every tag with the `tag` icon and "12 files" at the right; Enter opens a tag, whose rows are its files, each with the icon in the colour of its type and its folder at the right, cut at the start. There, Enter shows the file in its folder, Delete takes the tag off it, and Backspace on an empty field goes back to the tags. A tag no file has any more is gone from the lists. Empty lists say so in one line: "No tags yet. Type a name and press Enter to make the first.", "Nothing is tagged yet. T on a file or a folder gives it a tag."
- **The list of commands** opens with Ctrl+Shift+P, `?` or a click on "? Commands" at the end of the status bar. It has the frame of the list of folders: 560px, centred under the toolbar, the same field, with "Run a command: type part of its name or its key" while it is empty. Rows are 26px: the name of the command, and its keys at the right in Mono 11px `text-3`, as in the menu. It lists the commands that can run where the user is, in the order of the table in `src/commands.rs`, which is also where the key handler looks a key up: a command is in the list because its key works, and for no other reason. Typing narrows it to the commands that have every word in their name or at the start of a key, so `ctrl+c` finds Copy. A name that starts with what was typed comes first, then the names with a word that starts with it. The row with the cursor is a `bone` bar, and it is the first row after every letter. Enter or a click runs the command and closes the list. The arrows, Home, End and the page keys move. When nothing answers, one line in `text-3` says so. Esc, the key that opened it or a click outside closes it.
- **Changing a key** happens in that list. The keys of a row are a button, 18px tall, `raised` on hover: a press on it, or F2 on the row with the cursor, makes the next key one for that command. The row then reads "Press a key" where its keys were, and the line under the field says what the key will do: a new key is given to the command, a key it has is taken away, Esc leaves its keys as they are. The same line then says what happened: "X now runs it.", "M no longer runs it.", or that the key runs another command in the same place, with its name, in which case nothing changes. Two commands can share a key only where they never apply at once: the folder list and disk usage, two pages of the deletion list. A command whose keys are not the ones it started with shows an 18px `rotate-ccw` button at the right of its row. A press on it, or Delete on the row, gives the command its own keys back. A command can be left with no key: it still runs from the list. Every change is in force and saved at once, with the settings. The status bar, the menu and the texts that name a key show it as the user left it, and a hint whose command has no key is left out. A key that a command started with and no command has now does nothing.
- **The menu** opens on the right button or Shift+F10, at the pointer or under the cursor row: 248px, `deck`, 1px `line-2`, radius 6, rows 26px with the key in Mono 11px `text-3` at the right, groups split by a 1px `line`. The focused row is a `bone` bar, as in the lists. An action that cannot run is `text-3`. "Delete permanently" is `danger`. "Windows menu", under "Show in Explorer", closes this menu and opens the one Explorer has for the same files at the same point, drawn by Windows with whatever other programs have added to it. Shift+F10 or the Menu key with the menu open does the same, so the key pressed twice reaches it. It is not offered in the Recycle Bin nor in an archive. "Properties" is the last row, under a line of its own, as in Explorer. In a window too short for the whole menu it scrolls, and the row with the focus is kept in view.
- **A rename happens in the row**: the name becomes a 22px field on `hold` with a 1px `bone` border, with the name selected up to the extension. Enter keeps it, Esc drops it. A new folder is created first and then renamed the same way.
- **Settings** is a dialog, opened by Ctrl+, or by the 28px `settings` button in the title bar, left of the window buttons: 520px, titled "Settings", one 40px row for each setting with its name on the left and its values on the right as a segment like Stable / Nightly. The row with the keys is on `hover`, and its value in force has a 1px `bone` border. "Start with" is "Tabs from last time" or "One folder"; the second brings a row with that folder in Mono 12px `text-2`, which keeps its end, and the button "Use the open folder". "Enter on a picture" is "Opens it" or "Fills the window". "Space" is "Selects" or "Looks". "Theme" is "Dark", "Light", "High contrast" or "As Windows", and the window changes as the value does. "Language" is "English", each other language by the name it gives itself, or "As Windows", which is where it starts; the texts change as the value does. "Text size" is "100 %", "115 %" or "130 %", and the window is drawn again at once. The last two rows change Windows, not the settings file, so each is a button and not a segment, and nothing happens until it is pressed: "Explorer's menu" with "Add Open in Estiba" or "Remove Open in Estiba", and "Default file manager" with "Make Estiba the default" or, once it is, "Estiba" in `text-2` and "Give folders back". While Windows is asked how things stand the row reads "Asking Windows…" and has no button. A change Windows refuses is a notice in the status bar. Under the rows, one sentence in `text-2` says what the value in force does, in a space two lines tall so the dialog does not jump, and then the keys: ↑ ↓ go from setting to setting, ← → change it, Enter or Space goes to the next value, Esc or a click outside closes. A change is in force and saved at once. There is no Save button. The status bar and the menu name the keys as the settings leave them.
- **Renaming several** is a dialog, opened by F2 or the menu with more than one entry selected: 560px, "Rename 13 items", then two fields in Mono on `hold`, 30px, the one with the keys bordered `bone`. "Find" is the text to replace; left empty, the second field is the whole new name and its label reads "New name" instead of "Replace with". A file keeps its extension when the whole name is written. `*` stands for the name as it is and a run of `#` for the place in the list. Under a one-line reminder of those two, the names in Mono 12px on `chrome`: old in `text-2`, an arrow, new in `text`, or `text-3` when it does not change. Eight show, then "and 5 more". A name that cannot be given is `danger` and goes to the top, the line beside the buttons says why, and Rename is at 45% until none is left. Tab changes field, Enter renames, Esc or a click outside closes.
- **Selecting with the mouse**: a click takes the cursor and lets the selection go. Shift+click selects from the last click to this one. Ctrl+click adds one entry or takes it out. A drag that begins on the icon or the name of a row, or anywhere on a thumbnail, carries the file out of the window, and with it the rest of the selection when the file is part of it: Windows draws that drag, and other programs and the other pane take it. A drag that begins anywhere else over the list draws a box, `select` at 40% with a 1px `select-2` border, and selects every row or thumbnail it touches; with Ctrl held it adds to what was selected. Past the top or the bottom the list scrolls under it. A click on empty space lets the selection go. Nothing is dragged out of the Recycle Bin nor out of an archive.
- **Files dropped on a pane**, from another program or from the other pane, are copied into its folder, or moved with Shift held, as a job of the queue of copies. While they are over a pane, it has the `hover` background. Dropped on the folder they are in, they stay, and coming from elsewhere the notice says "What was dropped is already in this folder." The Recycle Bin and an archive take nothing, and say why.
- **A cut item** stays in its row at 45% opacity until it is pasted, whether it was cut here or in another program. Copy, cut and paste go through the Windows clipboard, so they work to and from Explorer.
- **A copy or move in progress** takes the left of the status bar: a 120 × 4px meter, "Copying 3 items: 1.2 GB of 2.8 GB", a pause button and a ×. Esc stops it. It is never a dialog. A paused one reads "Paused: 1.2 GB of 2.8 GB", its meter turns `text-3` and the button becomes play. With more than one, the text ends in "2 more in the list."
- **The list of copies and moves** opens over the bottom left, above the status bar, with Ctrl+J or a click on that text: 440px, `deck`, 1px `line-2`, radius 6, titled "Copies and moves". Each one is a row with "Copying 3 items to Photos", then "Waiting", "Paused" or the amount done in `text-2`, the pause and × buttons, and a meter as wide as the row. The row with the cursor has a 1px `bone` border. They run one at a time, from the top; pausing one lets the next start. Space pauses or goes on, Delete stops, Esc or a click outside closes the list.
- **A name that is taken** asks before anything is copied: a 520px dialog, "2 names are taken in Photos", the names in Mono on `hold` (five at most, then "and 4 more"), and four buttons: Cancel, Skip, Replace, Keep both. Keep both is the primary one and has the focus, so Enter never loses a file. Replace sends what is there to the Recycle Bin, never deletes it: where there is no Recycle Bin it replaces nothing, and the item is listed as not copied. S, R and K answer from the keyboard.
- **The status bar** shows the item count and size of the folder, the selection count and size, the marked count and total, the free space on the current drive, and 4–6 key hints for the current mode. A hint the edge of the window would cut is left out with the ones after it, and a narrow window shows two. The last one, "? Commands", always stays: a click on it opens the list of commands.
- Browse columns: minimum widths are parent 150px, current 290px, preview 280px. Under 1200px, the parent column is the first to shrink.
- **Layouts**: each pane shows its folder in one of three, and V or the layout button goes to the next. A new tab starts in the one chosen last. *Columns* (`columns-3`) is the three columns above. *Details* (`list`) and *thumbnails* (`layout-grid`) drop the parent column: the preview takes 36% of the width (280px at least) and the list has the rest.
  - Details: a row is the browse row with two more columns before the meter and the size, in Small `text-2`: the date and time (124px) and the type, "PDF file" (96px). A pane narrower than 560px drops the type, and one narrower than 460px the date. With both columns on show the header puts each order over its column, Name at the left and Size over the sizes, with the buttons between Name and Date.
  - Thumbnails: tiles at least 116px wide, as many to a line as fit, sharing the width evenly; a line is 120px tall. A tile is an 84px picture area over the name (Small, centred, one line, ellipsis), radius 4, with the states of a browse row. The picture is the thumbnail Windows keeps for photos and videos, fitted whole; anything else shows its category icon at 40px. A marked tile has `trash-2` 12px in `danger` on an 18px `hold` square in its top left corner. The arrows and `h j k l` move among the tiles, so only Enter opens and only Backspace goes up.
- **Two panes**: F3, or the `square-split-horizontal` button at the right of the column header, puts a second folder list where the parent column was. Each pane takes 30% of the width (290px at least) and the preview keeps the rest, so all three fit at 960px. When either pane is in details or thumbnails, the preview takes 25% (280px at least) and the panes share the rest. One pane has the keys: its cursor is the `bone` bar and its header has the orders and the new-folder button. The other shows its cursor as a `trail` row and its header names its folder (14px `folder` icon, the name in `text-3`). Each header ends in a 22px `x` that closes that pane. A press anywhere in a pane gives it the keys. The path, the filter and the preview follow the pane with the keys. The tab is named after both folders, left then right: "quay | hold".
- Disk usage: tree 520px (340px under 1200px wide, without the Files column; 590px from 1440px wide, with an "On disk" column after Size). A second name for a hard-linked file shows "link" in place of a size. Bottom panels are 268px tall (172px when the window is 640px tall), split 50/50.

## Disk usage and browsing

Disk usage is a separate mode, and it is also woven into browsing:

- In browse, every row in the current column shows a 32 × 4px meter of its share of the folder, filled with the category colour (`#7E8B87` for folders), next to its size. Folder sizes come from the last scan. Where no scan covers the folder, Estiba measures its folders in the background, from the top of the list down: a folder row shows no size and no meter until its own is known, and the status bar says "12 items, 3.4 GB so far" until all are. A size is kept for the next visit and measured again when something below the folder changes, when the folder comes back on show after half a minute or more, and on R or F5. Nothing is measured while a scan runs.
- The folder preview shows a split bar by category, the totals, and the six largest children.
- In disk-usage mode, the tree, the treemap, the "Files by size" list and the readout line under the map share one cursor. Selecting a tile expands the tree to that item. Enter on any of them opens that item in browse with the cursor on it.
- One list has the keys at a time: the tree, "File types" or "Files by size". Its cursor is bone, and the others keep theirs in the raised grey. `Tab` moves between them.
- Zooming makes one folder fill the map. A row of crumbs appears above the map only while zoomed, from the scanned folder down to the one shown.
- A filter rebuilds the tree, the map and both lists from the files that pass. It shows in the toolbar field and as a chip at the end of the legend, and the chip's cross clears it. Clicking a legend entry or an extension sets the filter for it, and clicking it again clears it.

Treemap drawing rules (custom-painted):

- Squarified layout, largest first. Top level is the drive's root children plus Free space (and Not read yet while scanning).
- A folder rect gets a 16px header (name + size in `text-2`, 11px) when it is at least 70 × 40px. Children are laid out inside with 1px padding. Depth-1 groups fill `#2E3735`, deeper groups `#29312F`.
- Leaf tiles are inset by 1px on the right and bottom (the gap is the parent fill). Skip tiles under 2 × 2px.
- Label when the tile is ≥ 58 × 17px (name). Add the size line when ≥ 30px tall. Ellipsize at the end. No label shadow.
- Hover: 1px inset `rgba(255,255,255,0.85)` outline. Cursor: 2px inset `#F4F7F5` plus 1px inset `tile-text` inside it.
- Marked: diagonal hatching over the tile (135°, lines 2px `rgba(18,22,21,0.62)` every 6px). The label sits on a chip of the tile's own colour so it stays readable. A marked folder gets the hatch over its whole rect plus a 2px inset `danger` outline.

## Component states

| Component | Rest | Hover | Cursor | Selected | Marked for deletion | Disabled |
|---|---|---|---|---|---|---|
| Browse row | `hold`, `text` | `hover` fill | Focused column: `bone` fill, `on-bone` text and icon, meter track `#C3CCC8`. Unfocused column: `trail` fill | `select` fill. Cursor + selected: bone with 2px inset `select-2` ring | `trash-2` 12px in the left gutter and size in `danger` (`danger-on-bone` inside the cursor bar). The name is unchanged | `text-3`, lock icon, no size (e.g. System Volume Information). Hidden files: name in `text-2` |
| Tree row (disk usage) | as browse row | `hover` | `bone` bar as browse | — | `trash-2` after the name, size in `danger` | "Not read yet" row in `text-3` |
| Treemap tile | category fill | white 1px inset | 2px white + 1px dark inset | — | hatching, label on chip | — |
| Tab | transparent, `text-2` | `#1D2322` | active: `deck` fill joins the toolbar, close button visible | — | — | — |
| Button | `raised`, 1px `line-2` | `#34403D` | focus: 2px `bone` ring, 1px offset | — | — | 45% opacity |
| Primary button | `bone`, `on-bone`, 600 | `#F1F4F2` | focus ring | — | — | 45% opacity |
| Danger button (outline) | transparent, `danger` text 600, 1px `#7A3236` | `danger-wash` fill, `danger` border | focus ring | — | — | 45% opacity |
| Danger button (final) | `danger-fill`, white 600 | `#E4434C` | focus ring | — | — | — |
| Segment | `text-2` | `hover` | on: `raised`, `text` | — | — | — |
| Deletion-list row | checkbox on (`bone`) | `hover`, remove (×) button appears | — | — | — | Skipped: checkbox off, row at 50% opacity, size struck through and excluded from the total |
| Input | `hold`, 1px `line-2` | — | focus: border `bone` | — | — | — |

No state uses a coloured strip on one side. Emphasis comes only from fill, inversion, a full outline, a glyph or hatching.

## Marking and deleting

- **M** toggles the cursor item (or every selected item) on the deletion list, in any view. Marking something inside a marked folder does nothing. Marking a folder absorbs marks inside it.
- **Delete** and **Shift+Delete** keep their Explorer meaning (Recycle Bin, and permanent with confirmation). The list is the reviewed path. The keys are the quick path.
- The deletion list shows each item with its location, size, date and a note when relevant: "Folder, N files", "In use by Docker Desktop", "Part of Windows". Items are sorted by size. The checkbox keeps or skips an item without removing it.
- A warning says that an item belongs to Windows or to an installed program, or that a program has it open, and names the program when Windows tells: "Part of Windows", "In use by Docker Desktop", "Has files in use by Code". It shows in three places: in the status bar when the item is marked, under its name in the deletion list (12px `triangle-alert`, then the text in `text`), and in the dialog. The summary panel counts the items that carry one. A warning never stops a deletion.
- The summary panel shows the total (big number), a drive bar (used, marked with hatching, free), Used now, Free now, Free after deleting, a warning when the total is larger than the Recycle Bin can hold, then the two actions. "Move to Recycle Bin" is primary (Enter). "Delete permanently" is a danger outline (Shift+Del). Under them: "Moving to the Recycle Bin frees the space only after you empty the bin."
- Permanent deletion always opens a dialog: red 1px border, title "Delete N items permanently?", what will be erased and that it cannot be restored, the first five full paths, one line per warning (14px `triangle-alert`, the item's name, the warning in `text-2`; four lines, then "and N more with a warning"), then **Cancel** (default focus) and **Delete 113 GB permanently** (`danger-fill`). The button repeats the amount, so the user confirms a number and not a generic "OK". Esc and clicking the scrim cancel. The dialog opens at once and the look for files in use runs behind it: "Looking for files in use…" in `text-3` until it ends.
- Moving to the Recycle Bin asks only when something carries a warning. It is the same dialog with a `line-2` border, the title "Move N items to the Recycle Bin?", the warnings, **Cancel** (default focus) and **Move to Recycle Bin** (primary).
- Where there is no Recycle Bin (a network share, WSL, most memory sticks), Delete opens the dialog for deleting for good, with the sentence "`\\server\share` has no Recycle Bin. These files cannot be restored." and the amount on the button.
- A place on another machine that the tab is not already on opens after it has answered. Until then the status bar says "Connecting to `\\server\share`…", and if it does not answer, "`\\server\share` could not be opened:" with what Windows said.
- The deletion list has pages. A 40px row under the toolbar holds a segmented control like the one for the views: **Marked** with the number of marks, **Suggestions** with their total size, **Duplicates** with what their extra copies take, **Held by Windows** with what could be added up, and **Log**. **Tab** and **Shift+Tab** go from page to page. The rest of the row is one line about the page in `text-2`: which scan the suggestions come from, how far the search for duplicates is, that Estiba does not delete what Windows holds, or what the log is.
- **Suggestions** are found in a finished scan and grouped by kind, in this order: temporary files, caches, old downloads, installers already installed, empty folders, build output and dependencies, package caches. A group's heading is a 36px row: chevron, title in 600, the count and one sentence on why the kind is safe in `text-3`, "N on the list" in `danger` when some are marked, the group's size, and **Add all** (which reads **Remove all** when all of it is marked). A group of more than twelve starts closed. An item is a 36px row with two lines: the name, then the reason in `text-2` ("Not touched for 5 months", "Git is installed", "Node packages. npm install brings them back") and its folder in `text-3`. On the right: the size, a button that shows the item in Browse, and a plus that adds it to the list. A marked item shows the red bin in the gutter, its size in `danger`, and an x in place of the plus.
- A suggestion is never marked for the user. Adding one makes an ordinary mark, with the same warnings and the same review before anything is deleted. After a deletion the suggestions update with the scan.
- Without a scan the page says where suggestions come from and offers **Go to disk usage** (Enter).
- **Duplicates** are files with the same content, found in a finished scan. The search starts when the user asks for it: the page first says how many files have the size of another one and how much they hold, with **Look for duplicates** (Enter). Estiba then reads those files: the first 64 KB, and all of it when that matches too. Groups show as they are found, the one whose extra copies take most first. Files under 64 KB, a second name of a file already counted (a hard link) and files that are not on this disk are left out. While it reads, the row of pages says how far it is ("1,200 of 8,400 files compared, 3.1 GB read") and ends in a 24px plain button, **Stop** (Esc). Afterwards it says how many files were compared, and the button is **Look again** (F5).
- A group's heading is a 36px row: chevron, the file type's icon in its colour, the name of the oldest copy in 600, "3 copies, 120 MB each" in `text-2`, "N on the list" in `danger` when some are marked ("No copy stays" when all are), what the extra copies take in 600 ("240 MB extra"), and **All but one**. That button marks every copy except the oldest one that is not on the list. When only one copy is left unmarked it reads **Off the list** and unmarks the group. A group of more than twelve starts closed. A copy is a 36px row with two lines: the name, then its folder in `text-3`. On the right: the date in `text-2`, a button that shows the copy in Browse, and a plus that adds it to the list. A marked copy shows the red bin in the gutter, its date in `danger`, and an x in place of the plus.
- One copy of a group always stays. The page does not mark the last copy that is not on the list, and says so in the status bar. A copy inside a marked folder counts as on the list. After a deletion the groups update with the scan, and a group left with one file goes away.
- **Held by Windows** lists what Windows keeps for itself and Estiba must not delete: the hibernation file, the page file of each drive (the swap file counts with it), the updates Windows downloaded, an earlier Windows, upgrade files and the restore points. It needs no scan. A row is as tall as its text: the title in 600 with the path in mono `text-3`, one sentence on what it is for and one on how Windows gives the space back, both 12px `text-2`. On the right, the size in 600 and one plain button that opens the place where it is reclaimed, or copies the command that does: **Copy the command**, **Open Performance Options**, **Open Storage settings**, **Open System Protection**. A folder reads "Measuring…" in `text-3` until it is added up. When Windows refuses to show a size it says so: "Size not shown", or "at least 2.1 GB" when only part could be read. The cursor row has the `trail` background, as in the list of marks. Nothing on this page can be marked.
- **Log** lists every deletion Estiba made, newest first, and keeps it between runs in `deleted.jsonl` next to the settings. A deletion is a 36px row: chevron, date and time in mono, the name of its largest item in 600 with "and N more", then "Deleted for good" in `danger` or "To the Recycle Bin" in `text-2`, and the size in 600. Opened, it shows its items as two-line rows (name, then the folder it was in, in `text-3`), with the size and a button that opens that folder in Browse, or the nearest one above it that is still there. A deletion names its 200 largest items and counts the rest: "and 60 smaller items, not listed by name". The summary panel on the right is the one of the list of marks: the total as the big number, "deleted in N deletions since" the first date, then Deleted for good and Moved to the Recycle Bin, and a note that the bin frees its space when it is emptied and that the log keeps the newest 500 deletions. Undoing a move to the Recycle Bin takes what came back out of the log. Sizes are measured just before the deletion.

## Scan states

| State | Scan row (40px, top of disk usage) | Body |
|---|---|---|
| No scan yet | — | Centered 560px block: "Choose a drive to scan", a bordered list of drives (icon, name, file system and usage, meter, Scan button; the system drive's button is primary), then "Scan the open folder" and "Open a saved scan". An NTFS drive of this computer also has a plain **Fast scan** button before Scan |
| Scanning, file table | — | The centered block of a scan that has nothing to show yet: "Scanning C:\", what was found so far with its meter, and in Mono `text-3` "Waiting for administrator rights" while Windows asks, then "The file table of C:". Stop. The table is read in seconds, so the tree does not fill in meanwhile |
| Scanning, folder by folder | "Scanning C:\. X of Y found in N files" (progress = found bytes / used bytes from the volume), Stop | Tree and treemap update live from what has been read. Unread bytes (used space minus found) are one "Not read yet" block |
| Scanned | "698 GB in C:\, 701 GB on disk, 234 GB free. Read from the file table at 10:12 and kept up to date." ("Scanned at" for a scan folder by folder), Compare, Export CSV, Save picture, Rescan, Scan something else | Tree, legend, treemap, readout, File types, Files by size |

Estiba never runs as administrator as a whole. A fast scan starts a second copy of Estiba that asks Windows for the rights, reads the file table and sends back names and sizes. When the user says no, a notice says that a fast scan needs them and nothing is scanned. When the table cannot be read, the drive is scanned folder by folder and a notice says so. While a notice is on show the status bar keeps two key hints, as a narrow window does, so that the sentence fits. Rescan measures a drive the way it was measured.

## Previews

All previews have 16px at the sides and 12px above and below. First the name (15/600, two lines at most), with its buttons at the right: 24px squares, radius 4, a 14px icon in `text-2`, `raised` under the pointer and while what they switch is on, with the icon in `text`. Each says what it does, and its key, in a small box on `deck` with a 1px `line-2` border when the pointer rests on it. They are, as far as each applies: the text a page is written as (`code`, C), wrap (`wrap-text`, W), the details (`info`, I), the checksums (`hash`, #), open (`external-link`), show in Explorer (`folder-open`) and fill the window (`maximize-2`, and `minimize-2` to go back, F). A preview narrower than 380px leaves out open and show in Explorer, which the menu has.

Under the name, 4px below, one line in Small `text-3` says what the file is: its type, or the language of a text, then its size, the dimensions of a picture or the length of music and video, the date, what git says and the tags. What belongs at its right end stays there: the number of lines, the bytes, "The start of it".

Then what the file shows, which takes all the room that is left. A file with something to show (a picture, music or video, a PDF, text, a document, bytes) keeps the two-column key-value list (labels `text-3`, 104px column) away until I or the `info` button asks for it; it then stands under what is shown, at most 40% of the height, scrolling when it is longer. The choice is kept. A folder, an archive and a file with nothing to show always have the list. The buttons of the Recycle Bin and of an archive stay at the bottom.

F gives the preview the whole view: the columns go, and the rail, the toolbar and the status bar stay. The arrows still go from file to file. F or Esc brings the columns back. A picture fills the window instead, as below. Enter, → or a double click on a file that has a view here does the same, and starts music or a video: opening a file means Estiba shows it. O, or "Open in its program" in the menu, hands it to the program Windows opens it with, and so does Enter on a file with no view here, such as a program. The settings can give Enter to the programs for every file.

- **Image**: fitted inside the column width on a `chrome` letterbox, radius 4. Type, then what the file says about the photo, each line only when it is there: Dimensions ("4032 × 3024"), Camera (the maker and the model, the maker once), Lens, Taken, Exposure ("1/250 s, f/2.8, ISO 400, 35 mm") and Place ("40.41680° N, 3.70380° W"). Then size (with exact bytes in `text-2`), modified. They are read in the background and come in a moment after the picture. A click on the picture fills the window. A photo from a phone (heic, avif) or a raw file from a camera is decoded by Windows in the background, one at a time, and the letterbox is empty until it is. When Windows has no codec for it, the file gets the "nothing to show" preview with a sentence that names the extensions from the Microsoft Store it needs.
- **A picture that fills the window** (F, or a click on the preview) takes the place of the toolbar, the rail and the view. The title bar and the status bar stay. Under the title bar, a 40px row on `deck` with a 1px `line` rule below: the 16px `file-image` icon in the images colour, the name (600, ellipsized), "3 of 12" in Small `text-2`, and "Marked" with a 12px `trash-2` in `danger` when the picture is on the deletion list. At the right, 28px icon buttons in groups divided by a 1 × 16px `line-2` rule: previous and next (`arrow-left`, `arrow-right`, dimmed at either end); zoom out (`minus`), the zoom as a percentage (44px, Small `text-2`), zoom in (`plus`), "Fit" and "1:1" as words, the one in force on `raised`; turn left and right (`rotate-ccw`, `rotate-cw`); the slideshow (`play`, `pause`); close (`x`). The picture is on `chrome`, in the middle. Fit shows all of it and never enlarges it. 100% is one pixel of the file on one pixel of the screen. The wheel zooms about the pointer, a drag moves a picture larger than the window, and it stops with its edge at the edge. A second press in a row goes between fit and 100%. Turning changes the view, not the file, and a photo is shown the way its camera says it was held. The slideshow stays 4 seconds on a picture and goes round. While a file is read the area is empty, and a file that cannot be decoded gets one centred sentence in `text-3`. The status bar has the size in pixels and in bytes on the left, and the keys of the viewer.
- **Video**: frame, then transport: 32px round play button in `bone`, elapsed, scrub track (4px; played part in `bone`; 12px thumb with a 3px `hold` halo), total, volume (a 16px speaker that mutes, and a 64px track). A click on the frame plays or pauses. A paused video shows a frame from a little way in, since the first one is often black, and until that frame is there the room says "Loading…" in `text-3`. A video whose sound Windows has no decoder for plays its picture alone, with a line in Small `text-3` between the frame and the transport: "No sound: Windows has no decoder for DTS." One whose picture it has no decoder for gets the "nothing to show" preview with "Windows has no decoder for ProRes video." Name, then type, length, picture (the codec, the size and the frame rate: "H.264, 1920 × 1080, 30 frames a second"), sound (the codec, the rate and the channels: "AAC, 48 kHz, stereo"), bit rate, size, modified.
- **Audio**: in the middle of the room, one under the other with 14px between: the 144px cover, radius 6, or without one a 72px bordered glyph; the title (16/600), the artist in `text-2` and the album in `text-3` from the tags, each centred and on one line; the waveform; under it the position and the length at the left ("1:02 / 3:45", Mono) and the volume at the right; then back 10 s, a 40px round play button in `bone` and forward 10 s, centred. Waveform 72px tall, 1px bars with 1px gaps, played part `bone`, rest `#414C49`; it fills in from the left while the file is read. Click or drag to seek. The details are type, length, sound (with the codec, as for video), bit rate, file name, year, genre, size, modified.
- **A file Windows cannot play** gets the "nothing to show" preview with that sentence. Nothing plays until it is asked to, and it stops when the cursor leaves the file.
- **PDF**: every page, one under the other in a list that scrolls with the wheel, each as wide as the room, with 6px of `chrome` between two. Only the pages in view and the ones next to them are drawn, with the pixels the room has and 6 million a page at most, and their pictures are let go as the view moves on. A page that is not drawn yet is a `hold` sheet of its own height, and a room that gets wider has its pages drawn again. `,` and `.` go to the top of the previous and of the next page, and the line under the name ends in "Page 3 of 12": the page at the top of the room. Until the document is open the room says "Loading…" in `text-3`. Name, then type, pages, paper size in millimetres of the page at the top, size, modified. A PDF Windows cannot open, or one that asks for a password, gets the "nothing to show" preview with a sentence that says so.
- **A presentation** (pptx, pptm, ppsx, potx, odp, otp): every slide, one under the other in a list that scrolls with the wheel, on `chrome`, radius 4, 16px at the sides, 12px above the first and below the last, and 12px between two. A slide is a sheet of the proportions the file gives it, as wide as the room and no taller than it, so that one is seen whole, with a 1px `line` around it that tells it from the room. Inside a sheet everything is the file's own and scales with it, and nothing of Estiba's theme is there: the background (a colour, a picture, or a gradient as its first and its last colour, and white where the file says none), then what the master and the layout put behind every slide, then the shapes of the slide where they stand and as large as they are. A text box has its paragraphs in the size, weight, colour, alignment and font the slide, its layout, its master and its theme give them, with bullets and numbers at their indents, and a paragraph is drawn in the one size most of its text has. A picture is cut as the file cuts it. A table is a grid with the fills of its cells. What does not fit a sheet is cut at its edge. Left out: charts, diagrams unless the file carries a picture of one, shapes other than a box, a rounded box, an ellipse or a straight line across or down, rotation, effects, animations, notes and video. Nothing is fetched from the network. Only the slides in view and the ones next to them are drawn. Their pictures are decoded as the view reaches them, no larger than they show, a sheet is white until its own is there, and they are let go beyond 128 MB. `,` and `.` go to the top of the previous and of the next slide, and the line under the name ends in "Slide 3 of 12": the slide most of the room starts with. A presentation of more than 300 slides shows the first 300 and says "Slide 3 of the first 300". One with no slides gets the "nothing to show" preview with "This presentation has no slides.", and one that is not what its name says, or asks for a password, is handed to Windows for its text like an older file.
- **A Word document or an OpenDocument text** (docx, docm, dotx, dotm, odt, ott, fodt): the pages it prints on, one under the other in a list that scrolls with the wheel, on `chrome`, radius 4, 12px at the sides, 12px above the first and below the last, and 12px between two. A page is a sheet of the size, the orientation and the margins the document gives that part of itself, as wide as the room and no larger than the paper itself at 96px to the inch, in the middle of a wider room, white in every theme, with a 1px `line` around it. Everything on a sheet is the document's own and scales with the width of the room, not with the text size chosen in the settings, and nothing of Estiba's theme is there. The lines are broken once, in the background, with the fonts of this computer, and the pages are true ones: a line is never cut by the end of a sheet, and a wider room shows the same pages larger, up to that size. Text has the family, size, weight, slant, colour and highlight the document, its styles and its theme give it, underlined, struck, raised, lowered or in small capitals where it says so, and text of several sizes stands on one baseline. A font this computer does not have is drawn in one like it (Arial for Liberation Sans and Helvetica, Times New Roman for Liberation Serif, Courier New for Liberation Mono, Calibri or Segoe UI for Carlito and Aptos, Cambria for Caladea, Segoe UI, Georgia or Consolas for other families by their kind). A paragraph has its alignment, justified too, its indents, the room above and below it, its line spacing, its tab stops with their leaders, its borders and its shading, and starts a new page where it says so. A list has the numbers or bullets its definition gives, at their indents. A table has its column widths, the borders, fills and margins of its cells, merged cells as one, text at the top, the middle or the bottom of a cell, and a row that does not fit goes on to the next page under the rows that head the table. A picture in a line stands in the line at its size, and one that floats has a line of its own near where it is anchored, at the side it is on. A text box is a box with its fill and border before the paragraph it is anchored to. Headers and footers are on every page with the number of the page, a footnote is at the foot of its page under a short rule, and endnotes come at the end. Left out: columns, text around a picture, hyphenation, charts, equations, diagrams, shapes without text, comments, the marks of tracked changes, and fields beyond what they last showed. Nothing is fetched from the network. Only the pages in view and the ones next to them are drawn. Their pictures are decoded as the view reaches them, no larger than they show, and they are let go beyond 128 MB. `,` and `.` go a screen back and forward, and the line under the name ends in "Page 3 of 12": the page most of the view starts with. A document of more than 1,200 pages shows the first 1,200 and says "Page 3 of the first 1,200". One that asks for a password gets the "nothing to show" preview with "This document asks for a password.", and one that is not what its name says is handed to Windows for its text like an older file.
- **Text and code**: the line under the name starts with the language and has "214 lines" on the right, or "First 4,000 lines" while the file goes on. The first 256 KB or 4,000 lines of a file are read, and the next ones when the view comes within 400 lines of the last it has, in the background and as far as 64 MB into the file; a file inside an archive stays at its start. Then a code block in Mono 12/18px on `chrome`, with the line numbers in `#4D5855` in a gutter of 44px, wider where they have more than four digits. A line longer than 2,000 bytes goes on in the next row, which has no number. A line longer than the block goes on below, under its own start and not under the number. W, or the `wrap-text` button, leaves every line on one row instead, and the block then goes sideways as far as the longest. A Markdown or HTML file has the `code` button and C to show as this text and not as a page. Syntax colours: keyword `#C6A4F2`, type `#7ACBB7`, string `#DDB77C`, comment `#68746F`, number `#E9A86B`, function `#8DB6F2`, macro `#E796BC`.
- **Folder**: name, big size, Contains / In total / Modified, the category split bar (10px, 1px gaps) with a legend of the top five, then what is inside as rows with meters. A press on a row goes into the folder with the cursor on it.
- **A workbook** (xlsx, xlsm, xltx, ods, ots, fods): the name, the line under it, then one sheet at a time in a box of radius 4 with its tabs under it. The sheet is the file's own and looks the same in every theme, as a page of a PDF does: white, with the lines between the cells in `#D4D4D4`, one device pixel thick, unless the sheet turns them off, and each cell in the font, the size, the colour, the fill, the borders and the alignment the file gives it. Columns and rows have the widths and heights of the file, hidden ones are left out, merged cells are one, and a text longer than its cell runs over the empty cells beside it. A number is written by its format (decimals, thousands, percent, currency, dates, fractions, sections for what is below zero, colours such as `[Red]`), with the separators, the names of the months and the short date of Windows, as Excel does. A number with no format gives up decimals to fit its column, and one with a format that does not fit runs over empty neighbours or is cut at the edge of its cell: no `####`. The sheet is as large as the text size of the settings makes everything, 100, 115 or 130 %. Around it is Estiba: the letters of the columns in a row 20px tall and the numbers of the rows in a column as wide as the longest number, both on `deck` in 11px `text-2` with 1px `line-2` between them, always in view; what the file freezes stays in view too, with a 1px `#9E9E9E` line after it, unless it would take more than 60 % of the room. Two thumbs, 6px thick and rounded, in black at 22 %, 40 % under the pointer and 60 % while dragged, lie over the right and the bottom edge of a sheet larger than its room: drag one, or click beside it to go a screen that way. The wheel scrolls down and, with Shift or a horizontal wheel, across. Under the sheet, a row 26px tall on `deck` has a tab for each sheet that is not hidden, 12px at each side, UI 12px in `text-2`, at most 200px wide with an ellipsis, `hover` under the pointer; the tab of the sheet on show is on `raised` in `text` and 600. A tab the file gives a colour has an 8px square of it, radius 2, before its name. More tabs than fit scroll sideways. The workbook opens on the sheet it was saved on. Only the cells in view are drawn, so a sheet of a million rows scrolls like a short one. A workbook keeps 2,000,000 cells at most: the sheet that goes past them says "The first 31,250 rows" at the right of the line under the name, and a sheet after it "Left out: the workbook is too large". Rotated text stands unrotated, patterns are one mixed colour, and charts, conditional formatting, comments and the shapes drawn on a sheet are left out.
- **A document** (a Markdown file, an HTML file, or the text of an older Office file or an RTF): the name, the same line under it as text has ("Markdown, 12 KB, modified …", and "The start of it" on the right when the file is longer than what is shown), then the page on `chrome`, radius 4, 16px at the sides and 12px above and below, UI 13/20px, scrolling. The text of a page is 720px wide at most and stands in the middle of a wider room. Headings are 600 at 20/26, 17/23 and 15/21px, then 13/20, with 18px above the first two levels and 14px above the rest. Paragraphs have 10px above, the items of a list 4px. A list stands 18px further in for each level, with its bullet, its number, its label as the document counts it ("b.", "iv.", "2.1") or its box (`check`, `square`, 12px) in `text-3` in a 24px column, which a longer label widens. Bold is 600, a link is underlined in `text-3` and does nothing, text the document underlines has a line in its own colour, struck text a line through it, code in a line is on `deck`. A block of code is Mono 12/18px on `deck`, radius 4, 8px and 10px of padding, and a line longer than the page goes on below. A quote stands 14px further in, in `text-2`, and has no bar down its side. A rule is 1px `line`. A table gives each column the width its longest cell asks for, between 36 and 320px, with 16px between two, a 1px `line` under each row and its head in 600. With room to spare the columns share it, and the table may then be wider than the text. With too little they narrow to 104px at least, and then the table scrolls sideways under a horizontal wheel or Shift and the wheel. A picture is as wide as the document has it and no wider than the page, and is not there until it is decoded. Raw HTML in Markdown is left out.
  - **HTML** shows what the page says and nothing it would do: no script, no style, nothing from the network, and nothing the page hides. A picture shows when the page carries it or it lies beside the page, and otherwise leaves the text that stands for it. A table that only lays the page out is read as the text in it.
  - An older Office file (doc, xls, ppt) and an RTF come as paragraphs alone, read by Windows.

  The wheel scrolls, and `,` and `.` go a screen back and forward. Checksums come under the page.
- **A font** (ttf, otf, ttc): a specimen on a `chrome` letterbox, radius 4, 16px padding, drawn from the outlines in the file in `text`: the capitals, the small letters and the figures at 22px, then "The quick brown fox jumps over the lazy dog" at 32, 24, 18, 14 and 12px, each wrapped to the column, as many as fit. A font without the alphabet shows the first 120 signs it has, at 28px. Name, then type, Family, Style, Version, Glyphs, "Varies in" for a variable font ("weight, optical size"), "Fonts in the file" for a collection, size, modified. Open, Show in Explorer. A file that is not a font gets the "nothing to show" preview.
- **An archive** (zip, 7z, tar, tar.gz) under the cursor: the name, the key-value list with "Contains" ("3 folders, 13 files", counted through all of it) and "Unpacked" after the size, and "Password" when files in it need one ("Every file needs it", "2 files need it"). Then what is at the top of it as rows with meters, folders first, a folder with the size of everything in it. Nothing shows while it is read. An archive with nothing in it says "This archive is empty." in the middle. One that cannot be read gets the "nothing to show" preview with the reason, and so does a tar larger than 256 MB, which would have to be read from end to end: "A tar this large is not read for its preview. Open it to see what is in it."
- **Bytes**, for a file with no other preview: the line under the name has the type, the size and the date on the left and the exact number of bytes on the right. Then a block in Mono 12/18px on `chrome`, 8px padding above and below and 10px at the sides, no wrapping. A line is the offset in hex in `#4D5855` (eight digits, more from 4 GB up), two spaces, the bytes in hex in `text` with a byte that is zero in `text-3`, two spaces, and the same bytes as characters in `text-2`, with a full stop for one that cannot be printed. A line holds 16 bytes, with a wider gap after the eighth, or 8 or 4 when the column is too narrow. Only the lines that fit are drawn, and only the part of the file they show is read. The wheel moves by lines, and `,` and `.` by a screen. A line that is not read yet shows its offset alone.
- **Checksums** are worked out when asked, never by themselves, and are let go when the cursor leaves the file or the file changes. They are lines of the key-value list, and in the text and bytes previews they come under the block. While the file is read: "Checksums", a 48 × 4px meter in `bone` and "Reading, 1.2 GB of 4.0 GB". Then "SHA-256" and "MD5", each in Mono 12px in groups of eight characters, which wrap between groups, with the `copy` icon at 14px in `text-3` at the right. A line is `hover` under the pointer and a click copies its checksum whole, without the spaces. `#` copies the SHA-256, and pressed again the MD5; the status bar says which is next and that it was copied. A file in the cloud is not read: the status bar says why.
- **Nothing to show**: the name with its buttons at the top, then in the middle of the room a 56px bordered glyph with the category icon, one sentence that says why ("This file is empty.", "Windows keeps this file closed to your account."), centred and no wider than 360px, type, size, modified, then Open and Show in Explorer.
- **A file in the cloud** (one that Windows says is offline, or fetched when it is opened or read) gets the "nothing to show" preview with "In the cloud, not on this disk. Opening it downloads it.", whatever its type, and F does not fill the window with it. Its browse row has the `cloud` icon at 12px after the name, in the colour of the size, and its thumbnail tile has it in `text-2` on an 18px `hold` square in the top right corner. The tile may still show a picture: Windows asks the provider for that one.
- **No access**: lock glyph, the name, and a sentence explaining that Windows keeps the folder closed, plus the size from the scan.

## Keyboard map

| Keys | Browse | Disk usage | Deletion list |
|---|---|---|---|
| ↓ / j, ↑ / k | Move cursor | Move in tree | Move cursor |
| → / l / Enter | Enter folder or open file; a zip, 7z or tar opens as a folder. A file with a view here gets the whole view, unless the settings hand files to their programs | Expand folder | — |
| ← / h / Backspace | Parent folder | Collapse, then go to parent | — |
| Home / g, End / G | First, last | First, last | First, last |
| Shift+↑ / ↓, Shift+Home / End / Page | Select from where the first one started to the cursor. In thumbnails, Shift+← / → too | — | — |
| Space, Insert | Toggle selection, move down. With Space set to look, Space fills the window with a picture and plays or pauses music and video, and Insert alone selects | Space: toggle selection | Space: keep or skip item |
| Ctrl+A | Select all | — | — |
| Ctrl+I | Invert the selection | — | — |
| Ctrl+C, Ctrl+X, Ctrl+V | Copy, cut, paste into the open folder | — | — |
| Ctrl+Shift+N | New folder | — | — |
| Ctrl+Z | Undo the last file operation | — | — |
| Ctrl+J | The list of copies and moves | Same | Same |
| V | Next layout: columns, details, thumbnails | — | — |
| F3 | Open a second pane, or close the one without the keys | — | — |
| Tab | Go to the other pane | Next list | — |
| Ctrl+Shift+C, Ctrl+Shift+X | Copy, move to the other pane | — | — |
| P | Play or pause the audio or video under the cursor | — | — |
| F | Give the preview the whole view, and a picture the whole window | — | — |
| O | Open the file in the program Windows opens it with | — | — |
| I | Show or hide the details under what the preview shows | — | — |
| W | Wrap the long lines of a text in the preview, or not | — | — |
| C | A Markdown or HTML page as the text it is written as, or as the page | — | — |
| , and . | Back and forward 10 s, one page of a PDF, one slide of a presentation, one sheet of a workbook, or one screen of bytes or of a document | — | — |
| - and + | Volume | — | — |
| S, Shift+S | Next sort order, reverse it | — | — |
| Shift+F10, Menu | Menu for the cursor item; again, the menu Windows has for it | — | — |
| M | Mark or unmark for deletion | Mark or unmark | — |
| Shift+Enter | Open with a program the user chooses | — | — |
| Alt+Enter | Properties, as Windows shows them | — | — |
| Y | Copy the path of what is selected | — | — |
| Ctrl+Shift+T | Open a terminal in the open folder | — | — |
| T | Tag what is selected | — | — |
| Shift+T | Every tag and the files that have it | — | — |
| Delete | Move to Recycle Bin (undoable) | Same | Remove item from list |
| Shift+Delete | Delete permanently (dialog) | Same | Delete permanently (dialog) |
| Enter | — | Show item in browse | Move to Recycle Bin |
| # | Checksums of the file under the cursor, then copy SHA-256, then MD5 | — | — |
| Z | Compress the selection, or the cursor entry, to a zip in the folder | Zoom the map in | — |
| E | Extract the archive into the folder; in an archive, what is selected | — | — |
| / | Filter this folder as you type | Filter tree | Filter list |
| Ctrl+L, Alt+D | Edit path | Edit path | — |
| Ctrl+D | Bookmark the open folder, or take it out | Same | Same |
| B | Pin what is under the cursor to the rail, or take it out | — | — |
| Ctrl+G | The list of folders to go to | Same | Same |
| Ctrl+P | The list of files found | Same | Same |
| Ctrl+F | Search below the open folder | — | — |
| Ctrl+Shift+F | Every file below the open folder, or the folder again | — | — |
| Ctrl+Shift+D | Compare the folders of the two panes | — | — |
| Ctrl+Enter | Open the folder of what a search found | — | — |
| F2 | Rename the cursor entry in its row, or everything selected in a dialog | — | — |
| Ctrl+1 / 2 / 3 | Switch to Browse / Disk usage / Deletion list | | |
| Ctrl+T, Ctrl+W, Ctrl+Tab | New tab, close tab, next tab | | |
| Alt+← / Alt+→ | Back, forward | | |
| Esc | Clear filter and selection, cancel path edit or rename, cancel a copy, forget what Estiba copied or cut | Stop scan while scanning | Close dialog |
| Ctrl+B | Open the Recycle Bin, or go back from it | Same | Same |
| R | In the Recycle Bin: put back where it was | — | — |
| Ctrl+, | Settings | | |
| F1 | Version and updates | | |
| Ctrl+Shift+P, ? | The list of commands | Same | Same |
| F2, Delete in the list of commands | Give the command a key or take one away, give it back its own | Same | Same |

On the Suggestions page of the deletion list the keys act on suggestions: ↓ ↑ j k, Home, End and the page keys move. → / l opens a group, ← / h closes it or goes to its heading. M or Space adds the item to the list or takes it off. A does the same for its whole group. Enter shows the item in Browse, or opens and closes a group. Tab goes to the next page. On the Duplicates page the keys move as on Suggestions. M or Space adds a copy to the list or takes it off, and on a heading it marks all but one. A marks all but one from any row of the group. Enter shows a copy in Browse, opens and closes a group, or starts the search when there are no results yet. F5 looks again and Esc stops a search. On the Held by Windows page ↓ ↑ j k, Home and End move, Enter does what the row's button says, and F5 looks again. On the Log page the keys move as on Suggestions: → / l opens a deletion, ← / h closes it or goes to its heading, Enter opens and closes a deletion or shows where an item was.

While a picture fills the window the keys are its own: ← → or h l go to the previous and the next picture, Home and End to the first and the last, and PageUp and PageDown do so even when the picture is larger than the window, where the arrows and h j k l move it instead. + and - zoom, 0 fits, 1 is 100%. R turns right and Shift+R left. P starts and stops the slideshow. M marks the picture, Delete and Shift+Delete delete it as in Browse, Enter opens it with Windows, and F or Esc goes back to the folder with the cursor on the picture.

The mockup implements the browse arrows/hjkl, Enter, Backspace, g/G, Space, Shift+arrows, Ctrl+A, M, /, Ctrl+L, Esc, Ctrl/Alt+1–3, the disk-usage tree keys, and Shift+Delete and Esc in the deletion list.

## Icons

**Lucide** (ISC licence), version 0.460.0. 24px grid, drawn at 16px with stroke 1.75 (14px in tables, 12px with stroke 2 in gutters). Every icon is monochrome and takes `currentColor`, so GPUI can tint it. Used: `folder`, `folder-open`, `file`, `file-video`, `file-image`, `file-audio`, `file-text`, `file-archive`, `file-code`, `file-cog`, `app-window`, `hard-drive`, `usb`, `house`, `monitor`, `download`, `image`, `film`, `star`, `clock`, `trash-2`, `lock`, `arrow-left`, `arrow-right`, `arrow-up`, `chevron-right`, `search`, `x`, `minus`, `square`, `plus`, `columns-3`, `list`, `layout-grid`, `square-split-horizontal`, `layout-dashboard`, `list-x`, `refresh-cw`, `shield-alert`, `triangle-alert`, `check`, `play`, `pause`, `skip-back`, `skip-forward`, `volume-2`, `rotate-ccw`, `rotate-cw`, `settings`, `hash`, `copy`. The app mark is custom: three filled rectangles (8 × 14, 5 × 8, 5 × 5 on a 16px grid, 1px radius), a three-block treemap.

## Themes

There are three: dark, light and high contrast. The settings choose one, or "As Windows": light or dark as Windows is, and high contrast while Windows is in one of its contrast themes. Dark is what a first start wears.

A theme changes colours and nothing else. Sizes, type, layout and icons are the same in all three, and the text size applies to each alike. Every token has a value in each theme, and the names in `src/theme.rs` are the dark ones: a view asks for `text` and gets the `text` of the theme in force.

| Token | Dark | Light | High contrast |
|---|---|---|---|
| `chrome` | `#151A19` | `#DCE1DE` | `#000000` |
| `hold` | `#1A201F` | `#F4F6F5` | `#000000` |
| `deck` | `#222927` | `#E8ECEA` | `#121615` |
| `hover` | `#262E2C` | `#E2E7E4` | `#232B29` |
| `raised` | `#2B3331` | `#FFFFFF` | `#232B29` |
| `raised-hover` | `#34403D` | `#EDF1EF` | `#37423F` |
| `line` | `#313A38` | `#D3DAD6` | `#75827E` |
| `line-2` | `#44504D` | `#B9C3BE` | `#C9D1CE` |
| `meter-track`, `group-1` | `#2E3735` | `#D9DFDC` | `#2A3230` |
| `meter-track-on-bone` | `#C3CCC8` | `#0C1211` | `#586360` |
| `group-2` | `#29312F` | `#E3E8E5` | `#1C2220` |
| `tab-hover` | `#1D2322` | `#E2E7E4` | `#1A201F` |
| `wave-rest` | `#414C49` | `#B4BEBA` | `#75827E` |
| `text` | `#DDE3E0` | `#18201E` | `#FFFFFF` |
| `text-2` | `#9AA6A2` | `#55625E` | `#D5DCD9` |
| `text-3` | `#6B7774` | `#7D8985` | `#A9B3AF` |
| `gutter-text` | `#4D5855` | `#97A29E` | `#A9B3AF` |
| `bone` | `#E3E8E5` | `#1F2A28` | `#FFFFFF` |
| `bone-hover` | `#F1F4F2` | `#2F3D3A` | `#E3E8E5` |
| `on-bone` | `#162020` | `#F1F4F2` | `#000000` |
| `on-bone-2` | `#4A5753` | `#B4BFBA` | `#333D3A` |
| `trail` | `#33403D` | `#D3DCD8` | `#2E3836` |
| `select` | `#2A4250` | `#CFE0EA` | `#153B52` |
| `select-2` | `#3D6075` | `#7FB0CC` | `#1D6FA3` |
| `danger` | `#F0525A` | `#C42F38` | `#FF6B72` |
| `danger-on-bone` | `#C42F38` | `#FF7A81` | `#B3202A` |
| `danger-fill` | `#D7353E` | `#C42F38` | `#FF6B72` |
| `danger-fill-hover` | `#E4434C` | `#AD242D` | `#FF8A90` |
| `on-danger` | `#FFFFFF` | `#FFFFFF` | `#000000` |
| `danger-wash` | `#362224` | `#F8E1E2` | `#4A1518` |
| `danger-line` | `#7A3236` | `#DFA0A4` | `#FF6B72` |
| `close-hover` | `#C42B1C` | `#F4A9A2` | `#A8200F` |
| `tile-text` | `#121817` | `#121817` | `#000000` |
| folder meter | `#7E8B87` | `#6B7774` | `#C9D1CE` |
| code: keyword | `#C6A4F2` | `#6F3FB5` | `#D4B8FF` |
| code: type | `#7ACBB7` | `#0F6B5A` | `#8FE3CF` |
| code: string | `#DDB77C` | `#7A4E08` | `#F0CC8F` |
| code: comment | `#68746F` | `#66726D` | `#A9B3AF` |
| code: number | `#E9A86B` | `#9A4A0C` | `#FFB87A` |
| code: function | `#8DB6F2` | `#2452AD` | `#A8CBFF` |
| code: macro | `#E796BC` | `#A62E69` | `#FFAFD2` |
| scrim | `rgba(10,13,12,0.62)` | `rgba(24,32,30,0.40)` | `rgba(0,0,0,0.78)` |

A treemap tile wears the category palette in every theme, with a dark label, and so does its swatch in the legend. What is drawn on a tile is also the same in all three: the stripes of a marked tile `rgba(18,22,21,0.62)`, the outline under the pointer `rgba(255,255,255,0.85)`, and the outline of the tile with the keys, `#F4F7F5` (white in high contrast) with `tile-text` inside it. The picture of a treemap that is saved to a file wears the theme the window is in.

### Light

The cursor is a dark bar with light text, and a primary button is the same dark with light text. A surface is lighter the more it holds: `chrome` behind the tabs, `deck` for the bars and the rail, `hold` for the lists, white for a button.

The palette of the tiles is made for a dark window: on `hold` in light its colours have between 1.8:1 and 3.2:1, which a 16px icon drawn in lines and a meter 4px tall do not survive. So off the tiles, a category is a deeper shade of its own hue, and every one of them has at least 3:1 on every light surface (4:1 on `hold`):

| Category | Tile and swatch | Icon and meter in light |
|---|---|---|
| Video | `#B48CE6` | `#8059AE` |
| Images | `#4FBFA5` | `#03806B` |
| Audio | `#E9A23B` | `#9F6804` |
| Documents | `#6FA0F2` | `#3D6AB8` |
| Archives and disk images | `#CDB07E` | `#8C7040` |
| Code | `#93C963` | `#538517` |
| Apps | `#EB8DB8` | `#AB537D` |
| System and libraries | `#7D8C99` | `#566571` |
| Other | `#A8978A` | `#76675A` |

The close button of the window turns a pale red under the pointer and not the red of Windows, because its glyph stays `text-2`.

### High contrast

For people who need more difference than the dark theme has, and for Windows in a contrast theme. It keeps the rules of the other two: colour belongs to the file types, there is one red, and no accent hue is added.

- **Surfaces are black.** `chrome` and `hold` are `#000000`. `deck` is a step off it so that the bars and the rail can still be told from the lists, and what a list puts under a row (`hover`, `trail`, `select`) stays dark enough for white text.
- **Text is white, and all of it can be read.** `text`, `text-2` and `text-3` each have at least 7:1 on `chrome`, `hold` and `deck`. `text-3` still means less important, but no longer hard to see.
- **Lines carry the layout.** With the surfaces this close, the dividers do the work the tints do in dark: `line` has at least 3:1 on every surface, and `line-2`, the border of a control, at least 7:1.
- **The cursor is a white bar with black text**, 21:1. A primary button and the focus ring are the same white.
- **The categories keep their palette.** Every colour of it has at least 3:1 on every surface here, so nothing is swapped. Labels on tiles are black.
- **The one red is lighter**, `#FF6B72`, 7.6:1 on black. The button that deletes for good is filled with it and its text is black, not white.
- **The scrim is darker**, so that a dialog stands apart from the window behind it.

It is Estiba's own palette. It does not take the colours of the contrast theme Windows is in.

## Directions considered and rejected

- **Navy and brass bay-plan theme**: rejected as nautical costume. The stowage idea survives only as the treemap carrying all the colour.
- **A single accent colour for cursor and focus**: any hue would collide with one of the nine categories. The inverted bone bar needs no hue.
- **Disk usage as a side panel inside browse**: the treemap needs about 900 × 400px to be readable, so it gets its own mode. Browse gets the size meters instead.
- **Folder tree sidebar in browse**: it duplicates the parent column. The rail holds only drives and bookmarks.
- **Path in the title bar with the tabs**: long paths would push the tabs off. Tabs go up, the path stays in the toolbar.
- **Light theme as primary**: people keep this window open all day next to dark editors and terminals, and the category colours read better on dark.
- **Showing marked items with a coloured row tint**: it fights the selection fill and the category colours. A gutter glyph, red size text and hatching in the treemap work in every view.
- **Inter or Segoe UI**: Segoe cannot be bundled, and Inter is the default choice for everything. Atkinson's distinct letterforms help with file names.
