# Releases veröffentlichen

OSULZER Connect fragt einmal am Tag `https://api.github.com/repos/OSULZER/osulzer_connect/releases/latest`
und installiert nur Dateien, deren minisign-Signatur zum eingebauten öffentlichen Schlüssel passt
(`src/update/sign.rs`, ein eigener Schlüssel nur für OSULZER Connect).

## Einmalig

1. Auf GitHub das öffentliche Repo **`OSULZER/osulzer_connect`** anlegen (Name genau so, sonst findet
   das Programm keine Updates) und dieses Projekt dorthin pushen:

       git remote add github https://github.com/OSULZER/osulzer_connect.git
       git push github main

2. Im Repo unter **Settings → Secrets and variables → Actions → New repository secret** das Secret
   **`MINISIGN_SECRET_KEY`** anlegen: Inhalt der passwortlosen geheimen Schlüsseldatei von OSULZER
   Connect (die ganze Datei, inklusive `untrusted comment:`-Zeile). Wer diesen Schlüssel hat, kann
   Updates signieren, die jedes installierte Programm annimmt: nur im Passwort-Manager aufbewahren.
   Geht er verloren, können installierte Programme keine Updates mehr annehmen.

## Jeder Release

1. In `Cargo.toml` die Version erhöhen (z. B. `0.2.0`), `cargo test`, committen, pushen.
2. Tag mit genau dieser Version setzen und pushen:

       git tag v0.2.0
       git push github v0.2.0

3. Der Workflow **Release** prüft Tag = Version und den eingebauten Schlüssel, testet und baut
   Windows (`osulzer-connect.exe` und das Setup `OSULZER-Connect-<version>-Setup.exe`, gebaut mit
   Inno Setup aus `windows/installer.iss`), Linux (`osulzer-connect-linux-x86_64`) und macOS
   (`OSULZER-Connect-<version>.dmg`), signiert jede Datei (`.minisig`, mit dem vertrauenswürdigen Kommentar `osulzer-connect <Dateiname> <Version>`, den das Programm prüft), prüft die Signatur gegen den
   Schlüssel im Programm und veröffentlicht den Release mit automatisch erzeugten Notizen und der Liste
   der Fremdlizenzen (`THIRD-PARTY-LICENSES.html`, aus `about.toml` und `about.hbs`).
   Fehlt das Secret oder passt der Tag nicht, bricht er ab und es wird nichts veröffentlicht.
4. Die Notizen lassen sich danach auf der Release-Seite bearbeiten; das Programm zeigt sie als
   Tooltip auf „Änderungen ansehen“.

## Hinweise

- Vorab-Versionen (`v1.2.0-rc1` oder als „Pre-release“ markiert) werden nie angeboten.
- Windows und Linux tauschen sich selbst aus (die alte Datei bleibt bis zum nächsten Start als
  `.old` liegen); macOS öffnet die Release-Seite.
- Die Mac-App ist nur ad hoc signiert (beim ersten Start Rechtsklick → Öffnen). Mit Apple-
  Entwicklerkonto `SIGN_ID` und `NOTARY_PROFILE` setzen, siehe `macos/build-mac.sh`.
- Das Windows-Setup installiert nur für das eigene Benutzerkonto (nach
  `%LOCALAPPDATA%\Programs\OSULZER Connect`), damit das eingebaute Update die Programmdatei ersetzen
  darf. Das Update lädt weiterhin `osulzer-connect.exe`, nicht das Setup.
- Lokal das Setup bauen: `cargo build --release`, dann
  `ISCC.exe /DAppVersion=<version> windows\installer.iss` (schreibt nach `out\`).
- Lokal auf einem Mac bauen: `bash macos/build-mac.sh` (`--native` nur für den eigenen Prozessor).
