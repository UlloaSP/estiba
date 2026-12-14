# Estiba

Estiba is a file explorer for Windows, written in Rust with [GPUI](https://www.gpui.rs/). One window does three jobs: it browses folders in three columns like ranger, shows what fills a disk like WizTree, and deletes what you no longer need.

It is one crate that builds one `estiba.exe`. [README.md](README.md) says what it does today, and [ROADMAP.md](ROADMAP.md) says what is missing.

## What makes Estiba worth using

People already have a file explorer. They switch to this one for four things, and no change is worth losing any of them.

### 1. It never waits for the disk

Reading a folder, measuring it, and scanning a drive all run in the background while the window keeps drawing. A scan covers every core. Anything that touches the file system goes through `cx.background_spawn`, and the views draw from what is already in memory.

### 2. It is hard to delete by accident

`Delete` moves files to the Recycle Bin. Deleting for good is a separate step: it asks first, and the dialog names how much will go. Marking with `M` deletes nothing. It adds to a list that the user reviews, with the total, before anything happens.

### 3. The keyboard reaches everything, and so does the mouse

Every action has a key, and the status bar shows the keys for the view you are in. Every action also has something to click. Neither is the second-class way in.

### 4. Colour belongs to the files

Each file type has one colour, used for its icon, its size bar and its treemap tile. The rest of the window stays neutral, with one red for danger. [design/DESIGN.md](design/DESIGN.md) has the palette, the type and the layout.

The design also says what to leave out: no coloured strip down the side of a box, no small label above a title, no uppercase labels, and no description under a title that is already clear.

## How to read this file

Understand the real constraint, then make the smallest change that gives the correct behaviour. Do not keep complexity because it is already there, and do not add machinery because it looks thorough.

Take what follows as good defaults, not hard rules. What the maintainer asks for wins.

## Terminology

- **you** = the agent reading this file. **maintainer** = Pablo Ulloa. **user** = a person using Estiba.
- **cursor** = the light bar on the current row. **mark** = an entry in the deletion list. **scan** = one measurement of a drive or folder, kept in memory as a tree. **tile** = a rectangle in the treemap. **rest block** = the tile that stands for a folder's files that are too small to draw. **rail** = the left column with drives and bookmarks.

## The three ways to hurt yourself

1. **Deleting real files.** Estiba deletes for real, and you are driving it on the maintainer's machine. Test deletion only in a throwaway folder that you created. Before you send `Delete` or click a button in the deletion list, check that the window shows that folder.
2. **Touching an Estiba you did not start.** The maintainer may have Estiba open while you work. Send keys and clicks only to the window of a process whose ID you captured when you launched it. Stop only that process. Never find one by name. An Estiba started while another runs from the same exe with the same settings opens no window: it hands its folder to the first, which comes to the front. Close yours before you start it again. If `cargo build` fails with "Access is denied", a running Estiba holds the exe: stop it if it is yours, and build with `--target-dir` somewhere else if it is not.
3. **Releasing by merging.** A push to `main` publishes a stable release of the version in `Cargo.toml`. Never push to `main` or merge into it unless the maintainer asks for a release.

## Check every view

The most common defect here is a change that works in the view you tested and is missing in the others. Before you call a change done, walk this list and say which entries applied:

- **Views.** Browse, Disk usage and Deletion list. A mark made in one shows in the other two. Sizes from a scan show in Browse.
- **Keyboard and mouse.** A new action needs a key in `Estiba::on_key`, a row in the table of `src/commands.rs`, something to click, a hint in the status bar, and a row in the README's key table.
- **Window sizes.** The window goes down to 960×600. Below 1200 wide, the rail shrinks to icons and the toolbar and legend shorten. Look at a small window and at a large one.
- **After a deletion.** The tree, the treemap, the totals and the lists update without a new scan. Anything new that is computed from a scan has to do the same.
- **Themes.** Dark, light and high contrast, chosen in the settings. Look at a change in all three.
- **Text size.** 100, 115 and 130 %, chosen in the settings. Look at a change at 130 % in the small window, where the least fits.
- **Awkward content.** Long names, deep paths, empty folders, folders Windows will not open, and a real drive. A demo folder hides what a drive with 400,000 files shows.
- **Docs.** Check whether the change makes the README or the roadmap wrong. Follow [Documentation](#documentation).

## Verifying

Before you call a change done, run what CI runs:

```
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

- If you changed `.github/scripts`, also run `node --test .github/scripts/release-meta.test.cjs .github/scripts/winget-manifest.test.cjs`.
- The toolchain is pinned in `rust-toolchain.toml`. GPUI 0.3 does not build with an older one.
- Tests cover what needs no window: the scan, the treemap layout, formatting, and the release scripts. Add a test when the logic can break without anyone seeing it. Do not add one to prove a single fix.
- The interface has no automated tests. Run `cargo run -- <folder>` and look at the result. Walk the flow as a user would, check the layout at both window sizes, and fix what looks rough before you hand back.
- Take screenshots with a demo folder, not with the maintainer's drives. The names of their files are private.
- The last two rows of the settings dialog write to the registry of the machine you are on. Do not press their buttons on the maintainer's. `src/shell.rs` has a registry in memory for its tests, and the round trip in a real one runs only on GitHub's machines.

## Branches and pull requests

- Do not commit, push or open a pull request unless the maintainer asks.
- Work on `feature/<topic>`, cut from `develop`. Pull requests go to `develop` and are squash merged. `main` only takes `develop` (a release) or `hotfix/<topic>`, with a merge commit. [CONTRIBUTING.md](CONTRIBUTING.md) has every step and the reason for each kind of merge.
- Titles are in English, imperative, with no prefix: `Hide free space in the treemap by default`. The title of a pull request becomes its commit on `develop`.
- Body: the problem in a sentence or two, then how you fixed it. Under Verification, say what you ran and what you saw.
- A change to the interface needs before and after screenshots. Upload them to the pull request. Never commit them.
- One request is one pull request. Split only when asked.

## Documentation

Most changes need no new documentation. The code can be read.

- `README.md` says what Estiba is, what you get, and how to install it. It only claims what works today. Update it when a change is visible to users.
- `ROADMAP.md` is the list of what works and what is missing. Tick an entry in the pull request that ships it.
- `design/DESIGN.md` is the source of the colours, sizes and layout. If you change one in `src/theme.rs`, change it there too. `design/mockup.html` is the mockup the design started from.
- `CONTRIBUTING.md` covers branches, pull requests and releases.
- When a change makes a text wrong, rewrite the affected part. Do not append a second account of the new behaviour.
- Do not commit implementation plans, research notes or scratch files.

## Where code lives

- `src/main.rs`: startup and the window.
- `src/app.rs`: the state and everything that changes it. Navigation, tabs, marks, deletion, the life of a scan, and the keys.
- `src/view_shell.rs`, `src/view_browse.rs`, `src/view_disk.rs`, `src/view_delete.rs`, `src/view_cleanup.rs`, `src/view_queue.rs`, `src/view_viewer.rs`, `src/view_pdf.rs`, `src/view_slides.rs`, `src/view_paper.rs`, `src/view_sheet.rs`, `src/view_settings.rs`: drawing. The shell is the title bar, toolbar, rail, status bar and dialogs. The queue is the copies and moves: their line in the status bar, their list, and the question on a name that is taken. The PDF is the pages of one in the preview, as a list that scrolls, the slides are those of a presentation, the same way, and the paper is the pages of a Word document or an OpenDocument text, the same way: it also measures the letters of this computer's fonts for their layout, and starts the thread that reads each document and lays it out as far as the view has got. The sheet is one sheet of a workbook, painted cell by cell as far as the view reaches, with the tabs of the others under it.
- `src/disk.rs`: the state of disk usage beyond the tree: which list has the keys, the zoom and the filter. `src/viewer.rs`: the picture that fills the window: its zoom, its turns and the slideshow.
- `src/cleanup.rs`: the state of clearing out beyond the marks: the look for warnings before something is deleted, the pages of the deletion list, the suggestions with their cursor, the search for duplicates and its groups, the look at what Windows holds, and the log of deletions as the page shows it. `src/caution.rs`: what makes a warning, without GPUI: the places that belong to Windows, and the files a program has open. `src/suggest.rs`: what a scan suggests clearing and why, also without GPUI. `src/duplicates.rs`: which files of a scan have the same content, the same. `src/held.rs`: what Windows itself keeps on a drive and how it is given back, the same. `src/deleted.rs`: the log of what was deleted, read and written, the same.
- `src/scan.rs`: the parallel scan and its tree. `src/listing.rs`: one folder read with sizes on disk and file numbers. `src/mft.rs`: an NTFS drive measured from its file table, the copy of Estiba that reads the table with administrator rights, and the pipe between the two. `src/treemap.rs`: the treemap layout. `src/query.rs`: the text a scan is filtered by. `src/export.rs`: a scan as a CSV table, written and read. `src/picture.rs`: the treemap drawn to a PNG. None of them knows about GPUI.
- `src/ops.rs`: copying, moving, renaming and making folders. `src/outside.rs`: what Windows itself does with a file when asked: the sheet of its properties, the choice of a program to open it, and a terminal in a folder. `src/media.rs`: playing audio and video with what Windows ships. `src/pdf.rs`: the pages of a PDF as pictures, also from Windows. `src/photo.rs`: a picture file as pixels, upright and turned as asked. `src/thumb.rs`: the thumbnail Windows keeps for a file. `src/clip.rs`: the files on the Windows clipboard. `src/watch.rs`: hearing from Windows when a folder changes. `src/syntax.rs`: what to colour in a line of code. `src/update.rs`: finding, checking and installing a newer release. None of them knows about GPUI.
- `src/settings.rs`: what is kept between runs. `src/settings_dialog.rs`: the rows of the settings dialog and what choosing in one does. A new setting is a field of `Choices` in the first and a `Row` in the second. `src/session.rs`: the open tabs as they are kept, and when they are written. `src/sizes.rs`: the sizes of the folders in a list where no scan covers them, measured in the background and kept. `src/far.rs`: places on another machine, asked in the background before they are opened and for the space on their drives. `src/instance.rs`: finding the Estiba that is already running and handing it a folder, without GPUI. `src/shell.rs`: the registry values that put Estiba in Explorer's menu and make it what opens folders, written and taken back, the same.
- `src/places.rs`: the folders the user has been in, how often and when, without GPUI. `src/jump.rs`: the user's own bookmarks, the count of where they stop, and the list of folders to go to. `src/view_jump.rs` draws that list. `src/find.rs`: finding a file by name in a scan, and the list of what was found. `src/view_find.rs` draws that list. `src/search.rs`: looking through a folder and all below it for names, for text in the files or for every file, without GPUI. `src/sweep.rs`: such a look in a pane, whose finds take the place of the folder's list. `src/git.rs`: what git says about the files of a repository and its branch, asked of the installed git without letting the repository run anything. `src/tags.rs`: the tags the user gives to files, kept by path in a file of Estiba's own, and the list that gives them and finds by them. `src/view_tags.rs` draws that list. `src/compare.rs`: the folders of two panes looked through for what differs, and the copies that bring them together. `src/view_compare.rs` draws that.
- `src/commands.rs`: the table of commands: the name of each, its keys and where it applies. The key handler looks a key up in it, and the list of commands shows it. `src/keys.rs`: the keys the user gave a command in place of its own, without GPUI. `src/palette.rs`: that list, its keys, and how it gives a command another key. `src/view_palette.rs` draws it.
- `src/files.rs`: reading folders, drives, bookmarks, and formatting sizes and dates. `src/cloud.rs`: the folders cloud storage keeps on this computer, as Windows lists them, without GPUI.
- `src/recycle.rs`: what is in the Recycle Bin, putting items back and deleting them for good, without GPUI. `src/archive.rs`: what is in a zip, a 7z or a tar, and the start of one file of it, the same: `list` and `read` are all a caller needs. `src/explorer.rs`: the menu Explorer has for files and the drag that carries them to another program, on a thread of their own, the same. `src/carry.rs`: files dragged out of a pane, dropped into one, and handed to that menu. `src/pack.rs`: a zip made of files, and an archive unpacked into a folder, as the queue of copies runs them, the same. `src/special.rs`: the panes that show something other than a folder on disk, which the Recycle Bin and the inside of an archive are: their paths, what can be done there, and the reading of them in the background. `src/view_special.rs` draws them.
- `src/theme.rs`: colours, sizes and the file categories, and what each colour is in the light theme and in high contrast. `src/look.rs`: which theme is in force, the one chosen in the settings or the one Windows is in. `src/lang.rs`: which language is in force, and a text in it, without GPUI: `t`, `tf!`, `tn!`, `tc!` and `en!`. `assets/lang/` has one file for each language besides English.
- `src/ui.rs`: the small pieces the views share, such as buttons, key hints and meters.
<<<<<<< HEAD
- `src/preview.rs`: what the preview works out in the background for the file under the cursor: which of its bytes are read and on show, what a photo says about itself, what is at the top of an archive, and its checksums when they are asked for. `src/view_preview.rs` draws it. `src/hex.rs`: a file read a piece at a time, and its bytes written as lines of offset, hex and text, without GPUI. `src/checksum.rs`: the SHA-256 and the MD5 of a file in one read, the same. `src/details.rs`: the camera, the moment and the place of a photo as Windows reads them, and the names of codecs, the same. `src/wic.rs`: a picture of a kind only Windows has a codec for (HEIC, AVIF, camera raw), decoded by it, the same. `src/markdown.rs`: the blocks a page is made of (headings, paragraphs, lists, code, tables, pictures), and a Markdown file read into them. `src/html.rs`: an HTML file read into those blocks, without GPUI: nothing of it is fetched or run. `src/ooxml.rs`: a Word file (docx) read into them from its zip, the same. `src/odf.rs`: an OpenDocument text (odt, its template and its flat XML form) read into them, the same. `src/markup.rs`: the tags and the text of XML and of HTML, one after the other, however badly formed, the same. `src/office.rs`: an Office document as what the preview shows of it, the same: a text document as paper from `src/docx.rs` or `src/odt.rs`, otherwise a page from `src/ooxml.rs` or `src/odf.rs` where they can read the file, otherwise the text Windows reads for its search, a presentation as slides and a workbook as sheets. `src/paper.rs`: what a text document is read into (paragraphs, tables and pictures with the look the file gives them, sections with their paper, heads and feet, in points), and the pages that is laid out on with whatever measures the letters, without GPUI. `src/docx.rs`: a Word file (docx) read into that, with what its styles, its numbering and its theme give each, the same. `src/odt.rs`: an OpenDocument text (odt) read into it, with its styles, the same. `src/slides.rs`: what a presentation is read into (slides of shapes with their place, fill, text and tables, in points), the tree its XML is read as, and its pictures, decoded as the view reaches them and let go behind it. `src/pptx.rs`: a PowerPoint file (pptx) read into slides, with what its layouts, its masters and its theme give each, without GPUI. `src/odp.rs`: an OpenDocument presentation (odp) read into them, with its styles, the same. `src/sheet.rs`: what a workbook is read into (sheets of cells with their values and their look, the widths and heights, what is merged and frozen, and which of its rows are read so far), a long part of a file handed over a piece at a time, the thread that reads a workbook on as far as the view asks, and the sheet on show with how far it is scrolled. `src/numfmt.rs`: the number formats of a sheet, read from their codes and written as Excel writes them, with what Windows says of separators and dates, without GPUI. `src/xlsx.rs`: an Excel file (xlsx) read into sheets as far as it is asked, with its styles and its theme, the same. `src/ods.rs`: an OpenDocument spreadsheet (ods, its template and its flat XML form) read into them, the same. `src/font.rs`: a font file as a specimen drawn from its outlines, and what it says about itself, the same.
=======
- `src/preview.rs`: what the preview works out in the background for the file under the cursor: which of its bytes are read and on show, what a photo says about itself, what is at the top of an archive, and its checksums when they are asked for. `src/view_preview.rs` draws it. `src/hex.rs`: a file read a piece at a time, and its bytes written as lines of offset, hex and text, without GPUI. `src/checksum.rs`: the SHA-256 and the MD5 of a file in one read, the same. `src/details.rs`: the camera, the moment and the place of a photo as Windows reads them, and the names of codecs, the same. `src/wic.rs`: a picture of a kind only Windows has a codec for (HEIC, AVIF, camera raw), decoded by it, the same. `src/markdown.rs`: the blocks a page is made of (headings, paragraphs, lists, code, tables, pictures), and a Markdown file read into them. `src/html.rs`: an HTML file read into those blocks, without GPUI: nothing of it is fetched or run. `src/ooxml.rs`: a Word file (docx) read into them from its zip, the same. `src/odf.rs`: an OpenDocument text (odt, its template and its flat XML form) read into them, the same. `src/markup.rs`: the tags and the text of XML and of HTML, one after the other, however badly formed, the same. `src/office.rs`: an Office document as what the preview shows of it, the same: a text document as paper from `src/docx.rs` or `src/odt.rs`, otherwise a page from `src/ooxml.rs` or `src/odf.rs` where they can read the file, otherwise the text Windows reads for its search, a presentation as slides and a workbook as sheets. `src/paper.rs`: what a text document is read into (paragraphs, tables and pictures with the look the file gives them, sections with their paper, heads and feet, in points), and the pages that is laid out on with whatever measures the letters, a few at a time as the window asks for them, without GPUI. `src/docx.rs`: a Word file (docx) read into that, with what its styles, its numbering and its theme give each, the same. `src/odt.rs`: an OpenDocument text (odt) read into it, with its styles, the same. `src/slides.rs`: what a presentation is read into (slides of shapes with their place, fill, text and tables, in points), the tree its XML is read as, and its pictures, decoded as the view reaches them and let go behind it. `src/pptx.rs`: a PowerPoint file (pptx) read into slides, with what its layouts, its masters and its theme give each, without GPUI. `src/odp.rs`: an OpenDocument presentation (odp) read into them, with its styles, the same. `src/sheet.rs`: what a workbook is read into (sheets of cells with their values and their look, the widths and heights, what is merged and frozen), a long part of a file handed over a piece at a time, and the sheet on show with how far it is scrolled. `src/numfmt.rs`: the number formats of a sheet, read from their codes and written as Excel writes them, with what Windows says of separators and dates, without GPUI. `src/xlsx.rs`: an Excel file (xlsx) read into sheets, with its styles and its theme, the same. `src/ods.rs`: an OpenDocument spreadsheet (ods, its template and its flat XML form) read into them, the same. `src/font.rs`: a font file as a specimen drawn from its outlines, and what it says about itself, the same.
>>>>>>> origin/develop
- `assets/`: fonts, icons and the logo, embedded in the exe by `src/assets.rs`. `build.rs` sets the exe's icon and makes the Media Foundation DLLs load on first use.
- `.github/workflows/`: CI and releases. `.github/scripts/release-meta.cjs` decides what a release run builds and what it is called. `.github/scripts/winget-manifest.cjs` writes the winget manifest of a release.
- `installer/`: the installer. `estiba.iss` is the Inno Setup script, `build.ps1` builds it from an exe, and `check.ps1` installs and uninstalls the result. `check.ps1` is for a CI runner: on the maintainer's machine it would uninstall the Estiba they use.

## Taste

- State and behaviour live in `src/app.rs`. Views read the state and draw it.
- Keys go through the one handler, `Estiba::on_key`. Do not add a second way to bind them. A key that is not a dialog's or a field's has a row in `src/commands.rs`: the list of commands shows that table and nothing else, and only a key in it can be changed by the user. A text that names a key asks `Estiba::key_now` or `Estiba::first_key` for it, since the user may have changed it.
- Colours and sizes are constants in `src/theme.rs`. A view does not invent its own. The colour constants are the dark theme, and `c` gives what one is in the theme in force: a colour that does not go through `c` stays dark in a light window. A new colour needs a row in `SHADES` there, and a place in the test that checks every colour has one. A size that holds text goes through `scaled`, or through one of the functions there such as `row_h`: a literal `px` stays the same when the user asks for larger text, which is right for spacing and wrong for a row.
- A text the user reads is written in English and goes through `lang::t`, `tf!` or `tn!`, and has a line in each file of `assets/lang`: a test fails when one is missing. A sentence is translated whole, never glued from pieces, since another language orders and inflects them its own way. [CONTRIBUTING.md](CONTRIBUTING.md#languages) has the rest.
- A row in a `uniform_list` goes through `ui::list_item`. Without it, the row shrinks to its content.
- Text that can grow gets a width and an ellipsis. A path keeps its end, since the end is what tells two paths apart.
- A scan never follows a symlink or a junction. Their files are counted where they really are.
- A new dependency needs a reason that twenty lines of code cannot give.
- Default to no comment. Write one only for a constraint or a quirk that the code cannot show.
- If a rule here fights the task in front of you, say so plainly and get the maintainer's go-ahead before you break it.
