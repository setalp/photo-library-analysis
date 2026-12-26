# AI dossier and privacy

The [README](../README.md#optional-the-ai-dossier) has the short version. This page
lists what the optional AI dossier sends, to whom, and what is kept.

When a run finishes with you marked as its owner, the app offers a longer dossier
written by Google's Gemini, which researches you and the people around you on the
web and tells your life as a story, with a quiz of 100 statements about you. It is off until you add your own Gemini API key, on a
Google project with billing enabled; the key is the only thing you enter. It is
never saved: the app keeps it in memory until you quit, asks for it again next time,
and sends it only to Google, in a request header. Each dossier
costs about $3–6, plus about $0.25 for each person researched (up to 40) and less
than $0.10 for each Google Maps request (up to 20): about $10–20 when 40 people are
researched. Each quiz costs about $1–4. Both are billed to that project, and the app
shows the estimate for your library before anything is sent. Nothing is sent until you press **Create my
dossier and quiz**, which shows the cost of both. The quiz is a request of its own, sent
by itself as soon as the dossier is back: the same text and the dossier. If it fails, or you
stop it, you keep the dossier, and **Write the quiz** tries again; **See exactly what will be sent…** shows the text word for
word first. What that text holds:

- **No photos.** No photo, face crop or thumbnail leaves your Mac.
- **Almost everything else, as written:** the names you gave people, children
  included, ID numbers, phone numbers, emails, addresses, usernames, links and
  every place, schools included, with its street and the names your offline maps
  have around it. The text opens with an overview: where and with whom each named
  person is pictured, your life year by year with your homes and workplaces in
  order, the years your photos do not place, the groups of people pictured
  together (a class, a team, a family), the camera and phone models your photos
  name, and every amount of money read in your photos. Then come your places, and
  your photos day by day: who is pictured on each day, so no one is placed on a
  trip or at an event from another day.
- **Hidden.** Bank and card numbers become labels such as `BANK-01` and
  `CARD-01`. They are found by their format, so one in an unusual format can slip
  through. People you left unnamed are not in the text at all.
- **Names and research.** You are called by your name in Photos, with its earlier
  versions and usernames commonly made from it, for the web research to try.
  Adults you named with a full name are researched too, their public profiles and
  social pages included: classmates and colleagues can settle a school or an
  employer, and your circles say something about you. Possible children are
  researched only lightly; everyone else is named but not researched. The dossier
  names no one you did not name in Library Atlas: a name read from your documents
  or screenshots counts only when it is yours or one you gave someone, and anyone
  else is described by what they were to you. Public figures may be named.
- **Partners.** Photos a partner or a shared album brought into your library are
  marked as someone else's, and trips seen only in your partner's photos are
  listed as theirs, with where your own camera was on those days.
- **Research first.** After Google Maps, you are researched in a request of your
  own that sends your name and its earlier versions, usernames made from it, the
  areas and years of your homes, workplaces and long stays, the adults you named
  who are often pictured together, and the years your photos do not place. Then
  up to 40 of those adults, those in most of your photos, are researched one by one, each in a request of its own
  that sends your name, theirs, the years and areas they appear in your photos,
  who they are pictured with, and the years your photos do not place, after your own
  request and its answer, as a school or employer you shared helps find them. This first look is short; only when it finds a page about
  someone does a second request look for the rest of their story. Gemini reads
  the answers before writing the dossier, and is told not to search again for
  anyone no page was found about. **See exactly what will be sent…** shows each
  request.
- **Google Maps.** Before the dossier, Google Maps is asked which building is at
  up to 20 homes and workplaces, those with the most days: each of those requests
  sends that place's position (where your photos were taken on the most days), its
  dates and the names your offline map has around it. The dossier shows Google
  Maps' answers (a building and a runner-up) with their sources, and may repeat
  them in its own text.
- **Sensitive guesses** about your income, religion, politics, sexuality, health
  and ethnicity or caste are included, each with its reasoning. About anyone else,
  only your partner's and parents' work and income are estimated, for your
  household's finances; never anyone's address or contact details.
- **What Google keeps.** The app deletes each stored request as soon as its result
  is saved; one it could not delete then is tried again while the app has
  your key, or when you next enter the same key. Otherwise Google
  keeps it for up to 55 days.
  Google keeps search requests for 30 days and a copy for abuse checks for 55
  days; these can't be deleted.
- **Limits.** Google's terms bar using other people's personal data without the
  consent the law requires, and this step sends other people's names, children's
  included, and researches named people.

The dossier and quiz are saved privately in the run's `cloud` folder.
**Delete AI dossier** removes them, the text that was sent and its private values
from your Mac. The local report is never changed.
