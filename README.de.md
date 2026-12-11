# OSULZER Connect

![OSULZER Connect: alle Server in einem Fenster](docs/images/hero.png)

[English](README.md) | Deutsch

Connect ist ein Terminal mit Tabs und gespeicherten Sessions für SSH, SFTP, FTP, Remote Desktop und
lokale Shells. Es überträgt Dateien direkt neben dem Terminal, bewahrt Ihre Passwörter in einem
verschlüsselten Tresor auf und gibt KI-Agenten wie Claude Code Zugriff auf Ihre Server, aber nur so
weit, wie Sie es erlauben, und jeder Zugriff steht im Protokoll.

Ein kostenloses Werkzeug von [OSULZER](https://www.osulzer.at) für Windows, macOS und Linux.

Alles im Detail: das [Handbuch](docs/manual.de.md).

## Funktionen

- **Sessions in Tabs:** SSH, lokales Terminal, WSL, SFTP, FTP und FTPS, Remote Desktop (RDP, direkt
  im Tab), VNC, Webadressen, Dateien und Ordner
- **Session-Manager** mit Ordnern und Unterordnern, Farben, Drag & Drop, Filter nach Art und
  Umbenennen direkt in der Liste
- **Dateiübertragung:** lokale Dateien und Serverdateien nebeneinander, eine Warteschlange mit
  mehreren Verbindungen, Pausieren und Fortsetzen, dazu die Dateien des Servers in der Seitenleiste
  einer SSH-Session
- **Passwort-Manager:** ein verschlüsselter Tresor mit Master-Passwort; eine Verbindung holt ihr
  Passwort von dort, oder Sie geben es beim Anlegen der Verbindung ein
- **Zugriffsschlüssel für Agenten:** Claude Code, Claude Desktop und andere MCP-Clients arbeiten mit
  Ihren gespeicherten FTP-, SFTP- und SSH-Servern. Jeder Schlüssel hat eigene Server und Rechte
  (lesen, hochladen, überschreiben, umbenennen, löschen, Rechte ändern), und jeder Zugriff steht im
  Protokoll
- **Team-Verbindungen:** Ein Computer gibt Session-Ordner (oder alle Sessions) über eine
  verschlüsselte Datei auf einem Netzlaufwerk oder in einem Cloud-Ordner frei; die anderen
  übernehmen sie mit einem Team-Passwort und bleiben auf dem aktuellen Stand
- **KI-Assistent** neben dem Terminal: Er sieht die letzte Ausgabe, schlägt Befehle vor und führt sie
  aus, wenn Sie zustimmen (jede OpenAI-kompatible API, Anthropic oder Claude Code)
- **Geteilte Ansicht** und ein eingebauter Texteditor mit Syntaxfarben und Suche
- **Neuer Tab mit einem Klick:** Das „+" bietet unter Windows PowerShell, cmd und jedes installierte
  WSL-System an, auf anderen Systemen die installierten Shells
- Import von Servern aus FileZilla und aus Ihrer SSH-Konfiguration, Backups von Sessions,
  Einstellungen und Tresor, signierte automatische Updates von GitHub, helles und dunkles Design,
  Deutsch und Englisch

<img src="docs/images/screenshot-terminal.png" width="800" alt="Eine SSH-Session im Tab: rechts das Terminal, links in der Seitenleiste die Dateien des Servers">

## Installieren

Laden Sie die Datei für Ihr System vom [neuesten Release](https://github.com/OSULZER/osulzer_connect/releases/latest).
Die Builds sind noch nicht code-signiert.

### Windows

1. `OSULZER-Connect-<Version>-Setup.exe` herunterladen und ausführen. Das Setup installiert Connect
   für Ihr Benutzerkonto, ohne Administratorrechte, mit Eintrag im Startmenü und Deinstallation.
2. Windows SmartScreen kann warnen, dass die App unbekannt ist: **Weitere Informationen** →
   **Trotzdem ausführen**.

Ohne Setup: `osulzer-connect.exe` ist das ganze Programm in einer Datei. In einen Ordner Ihrer Wahl
legen und starten.

SSH-Sessions nutzen den OpenSSH-Client, der bei Windows 10 und 11 dabei ist.

### macOS

1. `OSULZER-Connect-<Version>.dmg` herunterladen, öffnen und Connect nach **Programme** ziehen.
2. Die App ist nicht von Apple notarisiert. Beim ersten Start mit der rechten Maustaste anklicken und
   **Öffnen** wählen, oder unter **Systemeinstellungen → Datenschutz & Sicherheit** erlauben.

### Linux

1. `osulzer-connect-linux-x86_64` herunterladen (ein einzelnes Programm ohne Setup), dann
   `chmod +x osulzer-connect-linux-x86_64` und starten.
2. Nötig sind GTK 3 und der OpenSSH-Client (`openssh-client`). Optional: `tigervnc-viewer` für VNC,
   `freerdp3-x11` für Remote Desktop im eigenen Fenster statt im Tab.

Unter Windows und Linux aktualisiert sich Connect selbst; unter macOS führt es zur Download-Seite.
Jedes Update wird vor dem Installieren gegen eine Signatur geprüft.

## Erste Schritte

1. In der Session-Liste auf **Neu** klicken, die Art der Verbindung wählen und Server, Benutzername
   und Passwort eingeben. **Speichern und verbinden** legt die Session an und öffnet sie in einem Tab.
2. Wenn zum ersten Mal ein Passwort gespeichert wird, fragt Connect nach einem **Master-Passwort**.
   Es schützt den Tresor; ohne es kann niemand die gespeicherten Passwörter lesen, und es lässt sich
   nicht wiederherstellen. Wer nie gefragt werden möchte, wählt im Passwort-Manager **nie (kein
   Master-Passwort)**: Die Passwörter sind dann immer verfügbar, aber nicht mehr geschützt.
3. Sessions in Ordner sortieren: **Ordner** legt einen an, und Sessions lassen sich in einen anderen
   Ordner ziehen. Ein Doppelklick öffnet eine Session, ein zweiter langsamer Klick benennt sie um.

<img src="docs/images/screenshot-connection.png" width="800" alt="Das Fenster für eine neue Verbindung: links die Arten der Verbindung, rechts Server, Benutzername, Passwort und Ordner">

## Dateien

SFTP- und FTP-Sessions öffnen eine Dateiansicht mit Ihrem Computer links und dem Server rechts.
Übertragungen kommen in eine Warteschlange, laufen über mehrere Verbindungen und lassen sich
pausieren. Eine SSH-Session zeigt die Dateien desselben Servers in der Seitenleiste, oder mit
**Beides** Terminal und Dateien zusammen.

<img src="docs/images/screenshot-files.png" width="800" alt="Die Dateiansicht: lokale Dateien und Serverdateien nebeneinander, darunter die Warteschlange mit einem laufenden Upload">

## Team-Verbindungen

Unter **Einstellungen → Team** gibt ein Computer Verbindungen frei: einen Namen für das Team wählen,
einen Ort für die Team-Datei, den alle erreichen, ein Team-Passwort und entweder alle Verbindungen
oder bestimmte Ordner. Connect hält diese Datei aktuell. Auf den anderen Computern tragen Sie unter
**Team-Verbindungen übernehmen** die Datei und das Team-Passwort ein: Die Verbindungen des Teams
erscheinen in einem eigenen Ordner und werden beim Start und alle fünf Minuten abgeglichen. Dort
lassen sie sich nicht ändern; Ihre eigenen Verbindungen bleiben unberührt.

Das **Team-Passwort** wird geteilt und öffnet nur die Team-Datei; es wird auf jedem Computer einmal
eingegeben. Die übernommenen Passwörter liegen danach im eigenen Tresor dieses Computers, geschützt
durch das Master-Passwort des jeweiligen Benutzers. Niemand braucht das Master-Passwort eines
anderen.

Jeder Computer, der ein Team übernimmt, bekommt die echten Passwörter in den eigenen Tresor. Geben
Sie nur frei, was alle nutzen dürfen.

<img src="docs/images/screenshot-team.png" width="800" alt="Der Einstellungsbereich Team: ein Team-Name, die Team-Datei auf einem Netzlaufwerk, die freizugebenden Ordner und die Warnung, dass jeder Computer die echten Passwörter bekommt">

## Zugriff für Agenten

Unter **Einstellungen → Agenten** dem Schlüssel einen Namen geben und auf **Neuer Schlüssel** klicken.
Connect zeigt den Schlüssel einmal, zusammen mit der fertigen Einrichtung zum Kopieren. Danach
wählen Sie die Server, die dieser Schlüssel nutzen darf, und was er dort tun darf.

Claude Code:

```sh
claude mcp add osulzer-connect --env OSULZER_CONNECT_KEY=<Schlüssel> -- "<Pfad zu osulzer-connect>" mcp
```

Andere Clients (Claude Desktop, Cursor …):

```json
{
  "mcpServers": {
    "osulzer-connect": {
      "command": "<Pfad zu osulzer-connect>",
      "args": ["mcp"],
      "env": { "OSULZER_CONNECT_KEY": "<Schlüssel>" }
    }
  }
}
```

Ohne MCP funktioniert derselbe Schlüssel auf der Kommandozeile: `osulzer-connect ftp --help`.

Ein Schlüssel erreicht nur die Server, die Sie ihm gegeben haben, mit den Rechten, die Sie ihm
gegeben haben. Passwörter kommen aus dem Tresor und werden dem Agenten nie gezeigt. Arbeitet ein
Agent in der geöffneten App, sehen Sie, was er tut, und er fragt, bevor er etwas ersetzt oder löscht,
außer Sie haben das dauerhaft erlaubt.

<img src="docs/images/screenshot-agents.png" width="800" alt="Ein Agenten-Tab: Der Agent Claude Code möchte eine Datei hochladen und die vorhandene ersetzen, mit den Schaltflächen Erlauben, Alle erlauben und Ablehnen">

## Wo Ihre Daten liegen

Sessions und Einstellungen stehen in `state.json`, die Passwörter im verschlüsselten
`passwords.vault`:

- Windows: `%APPDATA%\osulzer-connect`
- macOS: `~/Library/Application Support/osulzer-connect`
- Linux: `~/.config/osulzer-connect`

Es wird nichts irgendwohin gesendet, außer an die Server, mit denen Sie sich verbinden, an GitHub
für die Update-Prüfung und, wenn Sie den KI-Assistenten einrichten, an den gewählten KI-Dienst.

## Kommandozeile

    osulzer-connect --session "<Name der Session>"   eine gespeicherte Session beim Start öffnen
    osulzer-connect --local                           beim Start ein lokales Terminal öffnen
    osulzer-connect --lang en|de                      Sprache für diesen Lauf
    osulzer-connect --debug                           das Debug-Protokoll schreiben
    osulzer-connect mcp                               MCP-Server für Agenten (braucht einen Schlüssel)
    osulzer-connect ftp --help                        Dateien auf gespeicherten Servern mit Schlüssel

## Selbst bauen

Voraussetzung: Rust (stable). Unter Linux zusätzlich:

```sh
sudo apt install build-essential pkg-config libssl-dev libgtk-3-dev libxkbcommon-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libasound2-dev
```

```sh
cargo test
cargo build --release
```

Auf einem Mac baut `bash macos/build-mac.sh` die App und das Disk-Image. Die Release-Dateien baut
GitHub Actions, siehe [.github/workflows/release.yml](.github/workflows/release.yml) und
[docs/RELEASING.md](docs/RELEASING.md).

## Lizenz

Apache License 2.0 mit der **Commons Clause**: Sie dürfen die Software nutzen (auch kommerziell),
verändern und weitergeben, aber weder sie noch einen Dienst verkaufen, dessen Wert im Wesentlichen
auf ihr beruht. Der Name „OSULZER" und das OSULZER-Logo sind nicht lizenziert und dürfen für
veränderte Versionen nicht verwendet werden. Siehe [LICENSE](LICENSE) und [NOTICE](NOTICE). Die
Lizenzen der verwendeten Bibliotheken stehen in `THIRD-PARTY-LICENSES.html` in jedem Release.

---

Von [OSULZER](https://www.osulzer.at).
