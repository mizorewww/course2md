#!/usr/bin/env python3
"""Writes a demo profile: seed.py en|zh PROFILE_DIR [before]

The profile holds what the app itself would have written (settings, workspace record,
library with its notes) for the fictional lectures in content/LANG.py. With `before`, the
eigenvalue lecture is not a note yet: it is the video that Home previews.
"""
import datetime, hashlib, importlib.util, json, pathlib, shutil, subprocess, sys

HERE = pathlib.Path(__file__).resolve().parent
code, root, before = sys.argv[1], pathlib.Path(sys.argv[2]).resolve(), "before" in sys.argv[3:]
spec = importlib.util.spec_from_file_location("content", HERE / f"content/{code}.py")
C = importlib.util.module_from_spec(spec)
spec.loader.exec_module(C)

config, cache = root / "config/course2md", root / "cache/course2md"
library = config / "desktop-local-library"
for folder in (config / "desktop-preferences", cache / "covers", cache / "subtitles", library):
    folder.mkdir(parents=True, exist_ok=True)

sha = lambda data: hashlib.sha256(data).hexdigest()
def dump(path, value, **kw):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, **kw))

def jpeg(slide, target):
    target.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["magick", str(HERE / f"slides/{code}/{slide}.png"), "-sampling-factor", "4:4:4", "-quality", "95", str(target)], check=True)
    return target

def when(month, day):
    """The day in this year, or in the last one when it is still to come: this year's dates show no year."""
    today = datetime.datetime.now()
    date = datetime.datetime(today.year, month, day, 20, 30)
    return int((date if date < today else date.replace(year=today.year - 1)).timestamp())

LIBRARY_ID = "library-" + "0c2d0e00-0000-4000-8000-000000000001"
identity = lambda video: f"online:youtube:{len(video)}:{video}"
link = lambda video: f"https://www.youtube.com/watch?v={video}"
course_id = lambda source: "course-" + sha(source.encode())[:32]
task_id = lambda course: "task-" + sha(f"{LIBRARY_ID}:{course}".encode())[:32]
clock = lambda t: f"{t // 60:02}:{t % 60:02}"
DONE = {"status": "succeeded"}
OUTCOMES = {"transcript": DONE, "screenshots": DONE, "proofreading": DONE, "summary": DONE, "translation": {"status": "not_requested"}, "exports": {}}

def speech(start, end, paragraphs):
    """The section's paragraphs, each given a share of its time by length."""
    total, at, out = sum(map(len, paragraphs)), start + 1.0, []
    for text in paragraphs:
        length = (end - start - 3) * len(text) / total
        out.append({"start": round(at, 1), "end": round(at + length, 1), "text": text})
        at += length + 1
    return out

def note(slide, title, channel, video, seconds, date, folder, tldr, body):
    source, made = identity(video), when(*date)
    course = course_id(source)
    home = library / course
    if slide == "eigen":
        parts = C.EIGEN["sections"]
        slides = [f"eigen-{n + 1}" for n in range(len(parts))]
        summary = {"tldr": C.EIGEN["tldr"], "key_points": C.EIGEN["key_points"],
                   "outline": [{"t": float(t), "title": name, "detail": detail} for t, name, detail, _ in parts]}
    else:
        parts, slides, summary = [(0, title, "", [body])], [slide], {"tldr": tldr, "key_points": [], "outline": []}
    ends = [part[0] for part in parts[1:]] + [seconds]
    frames, sections, timeline = [], [], []
    for n, ((start, _, _, paragraphs), end, picture) in enumerate(zip(parts, ends, slides), 1):
        image = f"frames/slide_{n:04}.jpg"
        jpeg(picture, home / image)
        said = speech(start, end, paragraphs)
        frames.append({"t": float(start), "image": image})
        sections.append({"t": float(start), "end": float(end), "image": image, "speech": said})
        timeline += [{"type": "frame", **frames[-1]}] + [{"type": "speech", **line, "cuts": "sentences"} for line in said]
    meta = {"title": title, "uploader": channel, "duration": float(seconds), "webpage_url": link(video), "extractor": "youtube", "id": source}
    markdown = f"# {title}\n\n> {summary['tldr']}\n" + "".join(f"\n## [{clock(int(s['t']))}]({link(video)}&t={int(s['t'])})\n\n![]({s['image']})\n\n" + "\n\n".join(p["text"] for p in s["speech"]) + "\n" for s in sections)
    dump(home / "document.json", {"schema": 1, "meta": meta, "sections": sections, "summary": summary}, indent=2)
    dump(home / "meta.json", meta, indent=2)
    (home / "course.md").write_text(markdown)
    (home / "timeline.jsonl").write_text("".join(json.dumps(line, ensure_ascii=False) + "\n" for line in timeline))
    files = sorted(str(p.relative_to(home)) for p in home.rglob("*") if p.is_file() and p.name != "manifest.json")
    dump(home / "manifest.json", {
        "schema": 2, "task_id": task_id(course), "course_id": course, "source_id": source, "title": title, "created_at_ms": made * 1000,
        "document": "document.json", "markdown": "course.md", "frames": frames,
        "assets": [{"path": f, "bytes": (home / f).stat().st_size, "sha256": sha((home / f).read_bytes())} for f in files],
        "outputs": [], "outcomes": OUTCOMES, "partial": False, "publication": sha(course.encode())[:32]}, indent=2)
    added[course] = made * 1000
    if folder:
        filed[course] = C.FOLDERS.index(folder) + 1
    tasks.append({**task(title, channel, video, seconds, made), "note_dir": str(home), "status": "completed", "outcomes": OUTCOMES,
                  "stages": {stage: {"phase": "completed"} for stage in ("source", "transcription", "screenshots", "proofreading", "summary", "publish")}})

def video_source(title, channel, video, seconds, **more):
    return {"input": link(video), "title": title, "author": channel, "duration": float(seconds), "cover": None, "cover_error": None,
            "identity": identity(video), "online": True, "subtitles": {"state": "none_found"}, "original_language": C.SUBTITLES["language"], **more}

def task(title, channel, video, seconds, at, **source):
    course = course_id(identity(video))
    return {"id": task_id(course), "library_id": LIBRARY_ID, "course_id": course, "source_id": identity(video), "title": title, "author": channel, "duration": float(seconds),
            "source": video_source(title, channel, video, seconds, **source), "work_dir": str(library / ".course2md/work" / course), "run_mode": "resume", "unread": False, "created": at, "updated": at}

added, filed, tasks = {}, {}, []
now = int(datetime.datetime.now().timestamp())
slide, title, channel, video, seconds = C.RUNNING
# Queued: the app starts it as it opens, with the stand-in engine (bin/course2md). Its subtitles
# are still unchecked, or the app would ask for a speech model before it starts.
tasks.append({**task(title, channel, video, seconds, now, cover=str(jpeg(slide, cache / "covers/thermo.jpg")), subtitles={"state": "unchecked"}), "status": "queued"})
eigen = next(entry for entry in C.NOTES if entry[0] == "eigen")
for entry in C.NOTES:
    if not (before and entry is eigen):
        note(*entry)

slide, title, channel, video, seconds, lines = C.PREVIEW
if before:
    slide, title, channel, video, seconds = "eigen-1", *eigen[1:5]
language = C.SUBTITLES["language"]
track = f"{identity(video)}:subtitle:provided:{language}"
stamp = lambda t: f"00:00:{t:02},000"
srt = "\n".join(f"{n + 1}\n{stamp(n * 6)} --> {stamp(n * 6 + 5)}\n{text}\n" for n, text in enumerate(lines))
(cache / "subtitles/chain.srt").write_text(srt)
selected = {"source_identity": identity(video), "track_id": track, "label": C.SUBTITLES["label"], "path": str(cache / "subtitles/chain.srt"), "events": []}
subtitles = {"state": "found", "warning": None, "tracks": [{"id": track, "language": language, "name": None, "kind": "unknown", "source_order": 0,
             "origin": {"kind": "online", "language_key": language, "automatic": False, "inline_text": srt}}]}
draft = {"id": "input-0c2d0e00-0000-4000-8000-000000000002", "revision": 1, "online": True, "input": link(video), "subtitle": None, "scroll": 0.0, "updated": now,
         "source": video_source(title, channel, video, seconds, cover=str(jpeg(slide, cache / "covers/chain.jpg")), subtitles=subtitles, selected_subtitle=selected)}

dump(config / "desktop-workspace.json", {
    "schema": 2, "revision": 1, "libraries": [{"id": LIBRARY_ID, "name": C.LIBRARY, "root": str(library), "previous_roots": []}], "default_library": LIBRARY_ID,
    "drafts": [draft], "current_draft": draft["id"], "tasks": tasks, "selected_task": None, "positions": {}, "reader_sources": {}, "collapsed": [], "storage_backups": []})
dump(config / "desktop-workspace.subtitle.json", {**selected, "events": [{"start": n * 6.0, "end": n * 6 + 5.0, "text": text} for n, text in enumerate(lines)]})
(library / ".course2md-library-id").write_text(LIBRARY_ID)
dump(library / ".course2md-library.json", {"folders": {str(n): name for n, name in enumerate(C.FOLDERS, 1)}, "courses": filed, "next_id": len(C.FOLDERS)}, indent=2)
dump(library / ".course2md-order.json", {"sorts": {}, "added": added, "read": {}, "holders": {c: c for c in added}}, indent=2)
# The interface language stays "follow system": COURSE2MD_LANG says what the system speaks.
dump(config / "desktop-preferences/application.json", {"schema": 1, "revision": 1, "value": {"language": "system", "desktop": {"setup_completed": True}}})
