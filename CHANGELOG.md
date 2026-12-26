# Previewer changelog

## 0.2.6 (not released yet)

- Opening Previewer from the app library shows a window: open a file, or drop one on it.
- Quick preview (Alt+Space in COSMIC Files) has a switch in that window and in the menu.
- Ctrl+O, or Open… in the menu, opens another file.

## 0.2.5 (2026-12-25)

- Keeps running when its log cannot be written.
- A preview asked for just as the app starts always opens.
- The package now includes the licenses of the fonts built into it.
- A file that cannot be previewed says why in plain words, such as "This file could not be opened".
- A file that is not there shows "File not found" under its own name.
- Keyboard shortcuts writes keys as "Ctrl+N", "Esc" and "F", with a comma between two keys.
- About links to "Source code".

## 0.2.4 (2026-12-22)

- Up, Down, Page Up and Page Down step through the folder in the floating preview too.
- The arrow keys keep working after the file on screen is deleted.
- PDF pages and converted documents fill the window and are sharp at any window size.
- Small tables no longer show a horizontal scrollbar.
- The Keyboard shortcuts page no longer cuts off long key names.
- New user manual.

## 0.2.3 (2026-12-22)

- The quick preview key works with the Sextant launcher: it previews the file selected there.
- Pressing the key again also closes a preview that a file manager or launcher opened.
- A menu with Keyboard shortcuts and About.
- New app icon.
- Fixed a crash that could happen when a window closed.

## 0.2.2 (2026-12-16)

- The window sizes itself to each file and stays centered as it resizes.
- Drag an edge, or use Ctrl+= and Ctrl+-, to resize. The next files keep your scale.
- Office documents show the whole page in a page-shaped window.
- Syntax highlighting for TypeScript, and for scripts and build files without an extension.
- Source code files can be opened with Previewer.

## 0.2.1 (2026-12-12)

- Spreadsheets (XLSX, XLS, ODS) show as a table with sheet tabs.
- Word, Writer, RTF and PowerPoint files show their pages when LibreOffice is installed, and their text when it is not.
- Thumbnails for spreadsheets, and for documents that carry a picture of themselves.
- `--install-shortcut` takes a key of your choice, and refuses one that is in use.
- The file name shows in the title bar.
- Archive listings keep each entry on one line.
- Fixed an error when the window closed at the same moment as the quick preview key was pressed.

## 0.2.0 (2026-12-12)

- Renamed from cosmic-previewer to cosmic-ext-previewer. The new `.deb` replaces the old package.
- Alt+Space previews the file selected in COSMIC Files (experimental, off until you turn it on).
- G-code, OBJ and PLY files, with thumbnails.
- SVG, camera RAW, AVIF, JPEG XL, animated WebP and APNG.
- Rendered Markdown, syntax highlighting, and CSV and TSV as tables.
- Contents of ZIP, 7z and tar archives.
- Flatpak and AppImage builds.
- An app icon.

## 0.1.0 (2026-12-11)

- First release: images, PDF, 3D models (STL, 3MF, STEP, glTF), fonts, video, audio and text.
