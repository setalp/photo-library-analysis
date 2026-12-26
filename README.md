# Library Atlas

Library Atlas reads your Google Photos export and writes a report about your life:
the people and pets in it, the places you lived and worked, your trips and your
important dates. Findings link to the photos they came from.

It runs on your Mac, and your photos never leave it.

This is an [Ente toy](https://github.com/ente-toys). It makes guesses, and some will
be wrong, so check the photos behind anything that matters.

## What you need

- A Mac with Apple Silicon (M1 or newer), 16 GB of memory and macOS 15 or later.
- About 7 GB free for a one-time model download, plus room for your results.
- Your Google Photos library, exported as ZIP files.

## Get started

### 1. Export your photos

Go to [Google Takeout](https://takeout.google.com), select only **Google Photos**,
and choose **.zip** as the file type. Download every part Google gives you, and
leave the parts zipped.

### 2. Install

Download the DMG from the
[latest release](https://github.com/setalp/photo-library-analysis/releases/latest),
open it, and drag **Library Atlas** into **Applications**.

The app is not notarized by Apple, so macOS may block it the first time. If you
trust it, try to open it once, then go to **System Settings → Privacy & Security**
and choose **Open Anyway**
([Apple's instructions](https://support.apple.com/en-us/102445)).

The first launch downloads the model. Later launches reuse it.

### 3. Start a run

Choose how much of your library to sample, select **Start run**, and pick all your
ZIP files. A small sample finishes sooner; a larger one finds more. You can stop at
any time and resume later.

### 4. Say who's who

The app pauses once to show the people and pets it found:

- Mark yourself as **This is me**. The report is about you.
- Name the people and pets who matter, and merge any duplicates.
- Leave everyone else unnamed. They stay out of the report.

Then select **Continue analysis**. You can't change these choices afterwards. If you
aren't among the faces, start a new run with a larger sample.

### 5. Read your report

When it's ready, select **View report**. Select **Sources** on a finding to see the
photos behind it.

## Optional: the AI dossier

After the report, you can have Google's Gemini write a longer version: your life
told as a story, with a quiz to see how much it got right. One click makes both, and
they are ready together. It is off unless
you add your own Gemini API key, from a Google project with billing enabled.

Before you use it, know that:

- **It sends text about your life to Google, never photos.** That includes the names
  you gave people, children too, and addresses, phone numbers and ID numbers read
  in your photos. Bank and card numbers are masked, though one in an unusual format
  can slip through.
- **It searches the web** for you and for adults you gave a full name. Google's
  terms require the consent the law asks for to use other people's data.
- **It makes sensitive guesses about you**, such as your income, religion, politics
  and health.
- **It costs money.** About $3–6, plus about $0.25 for each person researched, you included. With
  40 people, the most it researches first, that is about $10–20. The quiz adds about
  $1–4.

Nothing in the dossier is sent until you select **Create my dossier and quiz**. You can read
the exact text first with **See exactly what will be sent…**. See
[AI dossier and privacy](docs/ai-dossier.md) for the full list and how long Google
keeps it.

## How it works

1. **Read.** The app goes through your export and picks a sample of photos.
2. **Recognize.** It finds faces, pets and text, then asks you who's who.
3. **Understand.** A local AI model describes the photos and reads documents.
4. **Connect.** It combines dates, places, people and documents into findings, and
   keeps the photos behind each one.

All of this happens on your Mac. The app goes online only to download its model and
maps, and for the AI dossier if you use it. Map downloads show the map provider
roughly which areas your photos are from, but never your photos, exact locations
or names.

## Good to know

- Your runs are saved in `~/Library/Application Support/LibraryAtlas/Runs`.
- Finish a paused run before updating the app. A run continues only in the version
  that started it, and a report opens only in the version that made it.

## For developers

- [Build from source and contribute](CONTRIBUTING.md)
- [Architecture](docs/architecture.md)
- [Command line and workflow](docs/workflow.md)
- [Status and open quality work](docs/predictive-dossier-progress.md)
- [Dependencies and data credits](docs/dependencies.md)

This repository does not declare a project-wide license, and dependencies keep their
own terms. The bundled animal model is licensed for non-commercial use.
