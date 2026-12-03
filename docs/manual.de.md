# OSULZER Connect: Handbuch

[English](manual.md) | Deutsch

Dieses Handbuch beschreibt, was Connect kann und wie man es einrichtet. Die Kurzfassung steht in der
[Übersicht](../README.de.md).

## Inhalt

1. [Installieren und starten](#1-installieren-und-starten)
2. [Das Fenster](#2-das-fenster)
3. [Sessions](#3-sessions)
4. [Terminal](#4-terminal)
5. [Dateien übertragen](#5-dateien-übertragen)
6. [Passwörter](#6-passwörter)
7. [Team-Verbindungen](#7-team-verbindungen)
8. [Zugriff für KI-Agenten](#8-zugriff-für-ki-agenten)
9. [KI-Assistent](#9-ki-assistent)
10. [Sicherung und Import](#10-sicherung-und-import)
11. [Einstellungen](#11-einstellungen)
12. [Updates](#12-updates)
13. [Kommandozeile](#13-kommandozeile)
14. [Wo die Daten liegen](#14-wo-die-daten-liegen)

## 1. Installieren und starten

Die Dateien stehen auf der [Release-Seite](https://github.com/OSULZER/osulzer_connect/releases/latest).

| System | Datei | Hinweis |
|---|---|---|
| Windows | `OSULZER-Connect-<Version>-Setup.exe` | Installiert für das eigene Benutzerkonto, ohne Administratorrechte, mit Startmenü-Eintrag und Deinstallation |
| Windows, ohne Setup | `osulzer-connect.exe` | Das ganze Programm in einer Datei |
| macOS | `OSULZER-Connect-<Version>.dmg` | Öffnen und nach **Programme** ziehen |
| Linux | `osulzer-connect-linux-x86_64` | `chmod +x`, dann starten; braucht GTK 3 und `openssh-client` |

Die Builds sind noch nicht code-signiert. Windows SmartScreen fragt deshalb beim ersten Start nach
(**Weitere Informationen** → **Trotzdem ausführen**), macOS ebenfalls (Rechtsklick → **Öffnen**).

## 2. Das Fenster

- **Links** steht die Session-Liste mit Ordnern, einem Suchfeld und einem Filter nach Art der
  Verbindung.
- **Oben** liegen die Tabs. Das **+** rechts neben den Tabs öffnet ein Menü mit den lokalen Terminals
  dieses Computers (unter Windows PowerShell, cmd und jedes installierte WSL-System), dem Texteditor
  und „Neue Verbindung".
- **In der Mitte** zeigt der aktive Tab das Terminal, die Dateiansicht oder den Remote Desktop.
- **Geteilte Ansicht:** Zwei oder vier Terminals lassen sich nebeneinander anzeigen.

## 3. Sessions

Eine Session ist eine gespeicherte Verbindung.

**Anlegen:** **Neu** in der Session-Liste, die Art wählen und Server, Benutzername und Passwort
eingeben. **Speichern und verbinden** legt die Session an und öffnet sie.

| Art | Wofür |
|---|---|
| SSH | Terminal auf einem Server; auf Wunsch mit den Dateien des Servers in der Seitenleiste |
| SFTP, FTP, FTPS | Dateiansicht mit lokalen Dateien links und Serverdateien rechts |
| RDP | Remote Desktop direkt im Tab |
| VNC | Bildschirm eines anderen Rechners |
| Lokales Terminal, WSL | Shell auf dem eigenen Computer |
| Webadresse, Datei, Ordner | Öffnet das Ziel mit dem Standardprogramm |

**Ordnen:**

- **Ordner** legt einen Ordner an; Unterordner entstehen über das Kontextmenü eines Ordners.
- Sessions lassen sich in einen anderen Ordner ziehen. Mit Strg oder Umschalt markiert man mehrere.
- Ordner können eine Farbe bekommen (Rechtsklick auf den Ordner).

**Bedienen:**

- Ein Doppelklick öffnet die Session.
- Ein zweiter, langsamer Klick auf eine markierte Session benennt sie direkt in der Liste um.
- Der Rechtsklick bietet Ausführen, Bearbeiten, Duplizieren, Löschen und eine Desktop-Verknüpfung.

## 4. Terminal

- **Schriftgröße:** Unter **Einstellungen → Terminal** steht die Standardgröße für neue Terminals,
  mit Minus, Plus und einer Vorschau. **Strg + Plus** und **Strg + Minus** ändern die Größe nur im
  gerade offenen Terminal.
- **Kopieren und Einfügen:** Einstellbar sind „Beim Markieren kopieren", „Mit Rechtsklick einfügen"
  und eine Warnung vor dem Einfügen mehrerer Zeilen.
- **Anzeige:** Terminaltyp, Form des Cursors und die Länge des Verlaufs.
- **Protokoll:** Die Ausgabe eines Terminals lässt sich in Dateien mitschreiben.
- **Vollbild:** F11.

## 5. Dateien übertragen

SFTP- und FTP-Sessions öffnen eine Dateiansicht: links der eigene Computer, rechts der Server.

- **Übertragen:** per Ziehen auf die andere Seite oder über das Kontextmenü.
- **Warteschlange:** Übertragungen laufen über mehrere Verbindungen gleichzeitig und lassen sich
  pausieren und fortsetzen.
- **Ordnerverlauf:** Jede der beiden Listen merkt sich, welche Ordner sie gezeigt hat. Die
  Maustasten **Zurück** und **Vor** blättern in der Liste, über der der Mauszeiger steht.
- **Bearbeiten:** Eine Serverdatei lässt sich im eingebauten Editor öffnen; Speichern lädt sie
  wieder hoch.
- **In einer SSH-Session:** Die Dateien desselben Servers stehen in der Seitenleiste, oder mit
  **Beides** Terminal und Dateien zusammen.

Grenzen für Geschwindigkeit, gleichzeitige Übertragungen und das Verhalten bei vorhandenen Dateien
stehen unter **Einstellungen → Verbindungen**.

## 6. Passwörter

Passwörter liegen in einem verschlüsselten Tresor (`passwords.vault`), getrennt von den Sessions.

**Master-Passwort:** Wenn zum ersten Mal ein Passwort gespeichert wird, fragt Connect nach einem
Master-Passwort. Es lässt sich nicht wiederherstellen.

Im **Passwort-Manager** legen Sie fest, wann danach gefragt wird:

| Auswahl | Wirkung |
|---|---|
| bei jedem Start | Connect zeigt beim Start den Sperrbildschirm |
| nur, wenn ein Passwort gebraucht wird | Die Abfrage kommt erst beim ersten Verbinden mit gespeichertem Passwort |
| nie (kein Master-Passwort) | Der Tresor öffnet sich von selbst; es wird nie gefragt |

> **Ohne Master-Passwort sind die Passwörter nicht geschützt.** Wer an den Computer, an das
> Benutzerkonto oder an eine Kopie von `passwords.vault` kommt (auch in einer Sicherung), kann sie
> lesen.

**Weitere Funktionen im Passwort-Manager:**

- **Passwörter von Sessions speichern:** immer, nie oder nachfragen.
- **Zugangsdaten:** ein Benutzername mit Passwort unter einem Namen, den mehrere Sessions verwenden
  können.
- **Verschlüsselte Sicherung:** eine Kopie der Tresor-Datei exportieren oder eine importieren. Der
  Import ersetzt den ganzen Tresor.
- **CSV im Klartext:** alle Passwörter lesbar in einer Textdatei, nach einer Warnung.

## 7. Team-Verbindungen

Ein Computer gibt Verbindungen frei, die anderen übernehmen sie und bleiben auf dem aktuellen Stand.
Dafür braucht es nur einen Ort, den alle erreichen: ein Netzlaufwerk oder einen Cloud-Ordner.

### Freigeben

**Einstellungen → Team → Verbindungen freigeben:**

1. **Name des Teams:** So heißt der Ordner bei den Kollegen.
2. **Team-Datei:** der Ort der Datei (Endung `.octeam`).
3. **Umfang:** alle Verbindungen oder nur ausgewählte Ordner samt Unterordnern.
4. **Team-Passwort:** ein eigenes Passwort für das Team, mindestens acht Zeichen.
5. **Freigeben.**

Connect schreibt die Datei danach von selbst neu, sobald sich an den freigegebenen Verbindungen oder
ihren Passwörtern etwas ändert.

### Übernehmen

**Einstellungen → Team → Team-Verbindungen übernehmen:** die Team-Datei und das Team-Passwort
eintragen, dann **Übernehmen**.

- Die Verbindungen erscheinen in einem Ordner mit dem Namen des Teams und tragen ein Zeichen.
- Abgeglichen wird beim Start, alle fünf Minuten und über **Jetzt abgleichen**.
- Team-Verbindungen lassen sich hier nicht bearbeiten, umbenennen, löschen oder verschieben.
  **Duplizieren** legt eine eigene Kopie an.
- Eigene Verbindungen und Passwörter bleiben unberührt.
- Ist der Ort nicht erreichbar, gilt der zuletzt übernommene Stand.
- Ein Computer kann mehrere Teams übernehmen.

### Die Passwörter

| Passwort | Wer kennt es | Wofür |
|---|---|---|
| Team-Passwort | alle im Team | Entschlüsselt die Team-Datei; wird einmal eingegeben |
| Master-Passwort | nur der jeweilige Benutzer | Schützt den eigenen Tresor, in dem die übernommenen Passwörter danach liegen |

> **Jeder Computer, der ein Team übernimmt, bekommt die echten Passwörter.** Wer das Team-Passwort
> kennt und an die Team-Datei kommt, kann alle freigegebenen Passwörter lesen. Geben Sie nur frei,
> was alle nutzen dürfen.

Nimmt der freigebende Computer einen Server heraus, verschwinden bei den anderen die Verbindung und
ihr Passwort, außer eine eigene Verbindung nutzt denselben Zugang. **Freigabe beenden** hört auf zu
schreiben; was die Kollegen bereits übernommen haben, bleibt bei ihnen, bis sie das Team entfernen.

Freigeben und Übernehmen brauchen den offenen Passwort-Tresor.

## 8. Zugriff für KI-Agenten

Claude Code, Claude Desktop und andere MCP-Clients können mit den gespeicherten FTP-, SFTP- und
SSH-Servern arbeiten, ohne die Passwörter zu sehen.

1. Unter **Einstellungen → KI & Agenten** dem Schlüssel einen Namen geben und **Neuer Schlüssel**
   wählen. Connect zeigt den Schlüssel einmal, zusammen mit der fertigen Einrichtung.
2. Die Server wählen, die dieser Schlüssel nutzen darf, und die Rechte: lesen, hochladen,
   überschreiben, umbenennen, löschen, Rechte ändern.

Einrichtung für Claude Code:

```sh
claude mcp add osulzer-connect --env OSULZER_CONNECT_KEY=<Schlüssel> -- "<Pfad zu osulzer-connect>" mcp
```

Für andere Clients steht die Konfiguration in der [Übersicht](../README.de.md#zugriff-für-agenten).
Ohne MCP funktioniert derselbe Schlüssel auf der Kommandozeile: `osulzer-connect ftp --help`.

Jeder Zugriff steht im Protokoll. Arbeitet ein Agent in der geöffneten App, sehen Sie, was er tut,
und er fragt, bevor er etwas ersetzt oder löscht, außer Sie haben das dauerhaft erlaubt.

## 9. KI-Assistent

Der Assistent neben dem Terminal sieht die letzte Ausgabe, schlägt Befehle vor und führt sie aus,
wenn Sie zustimmen. Eingerichtet wird er unter **Einstellungen → KI & Agenten**: eine
OpenAI-kompatible API, die Anthropic-API, Claude Code oder ein lokales Modell. Der API-Schlüssel
lässt sich im Tresor speichern.

Was der Assistent sieht, geht an den gewählten KI-Dienst.

## 10. Sicherung und Import

**Sicherung** (**Einstellungen → Sicherheit**): Ein Backup ist ein Ordner mit `state.json` (Sessions,
Ordner, Einstellungen) und `passwords.vault` (der verschlüsselte Tresor). Connect sichert auf Wunsch
bei jedem Beenden und behält die eingestellte Anzahl. Zum Wiederherstellen kopiert man beide Dateien
in den Einstellungsordner.

**Import:** Das Menü **Sessions** übernimmt Server aus FileZilla und Hosts aus `~/.ssh/config`.

Für mehrere Rechner mit denselben Verbindungen sind die [Team-Verbindungen](#7-team-verbindungen)
gedacht, nicht die Sicherung.

## 11. Einstellungen

Die Einstellungen haben links eine Liste der Bereiche und oben ein Suchfeld, das alle Bereiche
durchsucht.

| Bereich | Inhalt |
|---|---|
| Allgemein | Sprache, Updates, lokale Terminals |
| Darstellung | Helles oder dunkles Design, was im Fenster zu sehen ist |
| Terminal | Schriftgröße mit Vorschau, Eingabe, Anzeige, Protokoll |
| Verbindungen | SSH und Dateiübertragung |
| Sicherheit | Passwörter und Sicherungen |
| KI & Agenten | Der Assistent und die Zugriffsschlüssel |
| Team | Verbindungen freigeben und übernehmen |

## 12. Updates

Connect fragt einmal am Tag bei GitHub nach einer neuen Version. Unter Windows und Linux ersetzt es
sich selbst; unter macOS führt es zur Download-Seite. Jede Datei wird vor dem Einspielen gegen eine
Signatur geprüft. Die Prüfung lässt sich unter **Einstellungen → Allgemein** abschalten.

## 13. Kommandozeile

    osulzer-connect --session "<Name der Session>"   eine gespeicherte Session beim Start öffnen
    osulzer-connect --local                           beim Start ein lokales Terminal öffnen
    osulzer-connect --lang en|de                      Sprache für diesen Lauf
    osulzer-connect --debug                           das Debug-Protokoll schreiben
    osulzer-connect mcp                               MCP-Server für Agenten (braucht einen Schlüssel)
    osulzer-connect ftp --help                        Dateien auf gespeicherten Servern mit Schlüssel

## 14. Wo die Daten liegen

| System | Ordner |
|---|---|
| Windows | `%APPDATA%\osulzer-connect` |
| macOS | `~/Library/Application Support/osulzer-connect` |
| Linux | `~/.config/osulzer-connect` |

Dort stehen `state.json` (Sessions und Einstellungen) und `passwords.vault` (die Passwörter). Es wird
nichts irgendwohin gesendet, außer an die Server, mit denen Sie sich verbinden, an GitHub für die
Update-Prüfung und, wenn Sie den KI-Assistenten einrichten, an den gewählten KI-Dienst.
