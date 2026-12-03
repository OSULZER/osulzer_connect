# Hero image and screenshots

## Hero

`hero.html` is rendered with headless Chrome, from this folder:

```
chrome --headless=new --hide-scrollbars --window-size=1280,640 --force-device-scale-factor=2 --virtual-time-budget=5000 --screenshot=../hero.png hero.html
chrome --headless=new --hide-scrollbars --window-size=1280,640 --force-device-scale-factor=1 --virtual-time-budget=5000 --screenshot=../social-preview.png hero.html
```

- Factor 2 gives `docs/images/hero.png` (2560×1280, README), factor 1 the 1280×640 social preview
  (`docs/images/social-preview.png`). Chrome needs network access for the Google Fonts.
- On Windows Chrome is `"C:\Program Files\Google\Chrome\Application\chrome.exe"`; it wants an absolute
  `file:///` URL for `hero.html` and an absolute `--screenshot` path.
- `app-overview.png` is the screenshot `sftp-side` from below; `icon.png` is `macos/icon-1024.png`.

## Screenshots

The app draws them itself, with the invented sessions in `demo/state.json` (no real servers, nothing
is connected). Copy `demo/state.json` into an empty folder and point the app at it:

```
OSULZER_CONNECT_CONFIG_DIR=<that folder> osulzer-connect --lang en --screenshot <file.png> --show <what>
```

| File | `--show` |
|---|---|
| `screenshot-terminal.png` | `sftp-side` |
| `screenshot-files.png` | `ftp-demo` |
| `screenshot-agents.png` | `agent-tab` |
| `screenshot-connection.png` | `editor` |
| `screenshot-sessions.png` | (none) |
| `screenshot-team.png` | `settings-team`, with a share added to the copy of `state.json` (`"team": {"share": {"name": "Office", "id": "0011223344556677", "path": "Z:/Team/Office.octeam", "folders": ["Customers"], "written": "demo"}}`) |

Copy `demo/state.json` anew before each run: the app saves its settings into the folder.
