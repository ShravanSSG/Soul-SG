# _Soul-SG_ 
<div align="center">

<img src="assets/logo.png" alt="Soul-SG logo" width="120">

# Soul-SG

### Feel every song. See every line.

A desktop music player for Windows that brings your music, playlists and lyrics<br>
together in a clean, dark, distraction-free interface.

![Tauri](https://img.shields.io/badge/Tauri-desktop-24C8DB?style=for-the-badge&logo=tauri&logoColor=white)
![React](https://img.shields.io/badge/React-UI-61DAFB?style=for-the-badge&logo=react&logoColor=black)
![TypeScript](https://img.shields.io/badge/TypeScript-code-3178C6?style=for-the-badge&logo=typescript&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-backend-000000?style=for-the-badge&logo=rust&logoColor=white)

![Version](https://img.shields.io/badge/version-1.11.0-FA002E?style=for-the-badge)
![Platform](https://img.shields.io/badge/platform-Windows-1F1F1F?style=for-the-badge)
![Architecture](https://img.shields.io/badge/arch-x64-1F1F1F?style=for-the-badge)

**Created by Shravan Ghogare**

</div>


---

## 🧭 Contents

| Explore | Use | Build |
| --- | --- | --- |
| [About](#-about-soul-sg) | [Screenshots](#-screenshots) | [Architecture](#-architecture) |
| [Design](#-design-philosophy) | [Features](#-features) | [Development](#-development) |
| [Developer](#-developer) | [Installation](#-installation) | [Contributing](#-contributing) |

---

## 🎧 About Soul-SG

Soul-SG is a Windows desktop music application built around two things: finding something to play and enjoying it once it starts.

The **Home** screen lays out music collections in themed rows, so you can pick a mood without knowing a song title. When a track is playing, the fullscreen view turns the window into a listening space with large artwork and lyrics side by side. Everyday controls stay close in a compact player bar, while navigation, your library and your playlists live in the sidebar.

---

## 🎯 Design Philosophy

| Principle | How it shows in the app |
| --- | --- |
| **Content first** | Album and collection artwork carries the colour against a dark interface. |
| **Controls within reach** | A floating player bar keeps playback, lyrics, queue and volume together. |
| **Simple navigation** | Search, Home, New, Downloads and playlists sit in one sidebar. |
| **Focus when you want it** | The fullscreen view removes browsing and leaves the song and its words. |

---

## 📸 Screenshots

<div align="center">

### Main Application Layout

<img src="assets/main-layout.png" alt="Soul-SG home screen with sidebar, music collections and player bar" width="100%">

<sub>Discover collections, move through your library and control playback from one screen.</sub>

<br><br>

### Fullscreen Layout

<img src="assets/fullscreen-layout.png" alt="Soul-SG fullscreen player with album art, playback controls and lyrics" width="100%">

<sub>Large album art on one side, lyrics with the current line highlighted on the other.</sub>

</div>

---

## ✨ Features

### 🔎 Discovery

- **Home:** Themed rows of collections, each card showing its artwork, title and artists. Rows scroll sideways for more.
- **New and Search:** Dedicated sidebar entries for exploring and finding music.

### 🎵 Playback

| Control | What it does |
| --- | --- |
| **Play / Pause** | Starts or holds the current track. |
| **Previous / Next** | Moves between tracks. |
| **Shuffle** | Mixes up the playing order. |
| **Repeat** | Replays music instead of stopping at the end. |
| **Progress bar** | Shows how far into the track you are. |
| **Volume** | Adjusts loudness from the player. |
| **Queue** | Opens the list of what plays next. |
| **More options** | A menu for additional actions on the track. |

### 🎤 Lyrics

The current line is shown large and bright, while surrounding lines fade and blur so your eyes stay in the right place. Lyrics can appear in their original script, as in the Malayalam example above.

### 🖥️ Fullscreen Experience

Large album art sits beside the lyrics, with the track title, artists, elapsed time and remaining time underneath. A soft, warm backdrop keeps attention on the music, and a single arrow takes you back.

### 📚 Library

- **Downloads:** Its own entry under Library.
- **Playlists:** Listed in the sidebar, with an indicator beside the one that is playing.

---

## 🪟 Desktop Experience

Soul-SG uses a two-pane desktop layout: a fixed sidebar for getting around and a wide content area for browsing. Window controls are blended into the dark interface, and the settings button sits at the bottom of the sidebar.

---

## 🧩 Architecture

Soul-SG is a Tauri application: the interface is written with React and TypeScript, and the native side is written in Rust.

```mermaid
flowchart LR
    UI["Interface<br/>React + TypeScript"] <-->|"Tauri IPC"| Core["Native backend<br/>Rust"]
    Core <--> OS["Windows"]
```

| Technology | Role |
| --- | --- |
| **React** | Builds the screens and interactive controls. |
| **TypeScript** | Adds type checking to the interface code. |
| **Tauri** | Packages the app for desktop and connects the interface to Rust. |
| **Rust** | Runs the native side of the application. |

---

## 🚀 Installation

**Requirements:** Windows (x64)

**Installer:** `Soul-SG_1.11.0_x64-setup.exe`

| Step | What to do |
| :---: | --- |
| **1** | Download the installer from this repository’s **Releases** section, once it is published. |
| **2** | Run the installer. |
| **3** | Follow the installation steps. |
| **4** | Launch **Soul-SG**. |

> [!NOTE]
> The installer is currently unsigned, so Windows may display a security warning.

### About `soul-sg.exe`

`soul-sg.exe` is provided separately from the installer. It has not been verified as a portable version, so the installer is the recommended way to use Soul-SG.

---

## 🛠 Development

Building a Tauri app on Windows needs:

- [Node.js](https://nodejs.org) and a package manager
- [Rust](https://www.rust-lang.org/tools/install)
- Microsoft C++ Build Tools
- Microsoft Edge WebView2 Runtime

The [Tauri prerequisites guide](https://tauri.app/start/prerequisites/) explains the setup. The project’s development and build scripts are defined in `package.json`.

---

## 🤝 Contributing

Bug reports and suggestions are welcome through the repository’s **Issues** tab. Include your Soul-SG version, what you did, what you expected and what happened. For a larger change, please open an issue to discuss it before writing code.

**Security:** Do not post sensitive details in a public issue. Open an issue asking for a private way to report the problem.

---

## 👨‍💻 Developer

<div align="center">
    
<img src="assets/i.png" alt="Soul-SG logo" width="120">

### _Shravan Ghogare_

**Creator and Developer of Soul-SG**

_Shravan Ghogare_ develops Soul-SG, a desktop music application for Windows.

</div>
