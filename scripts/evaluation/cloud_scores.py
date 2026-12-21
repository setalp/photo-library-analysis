#!/usr/bin/env python3
"""Compare the AI dossiers made on this Mac, as numbers only: research, size, cost and
the quiz score, one row per run, oldest first.

Reads each run's `cloud` folder: the replies and the quiz the app saved. Nothing is sent
anywhere, and no text from a run is printed: only counts and shares.

    python3 scripts/evaluation/cloud_scores.py            # every run
    python3 scripts/evaluation/cloud_scores.py --topics   # with True shares by topic
"""
import argparse
import json
from pathlib import Path
import re

RUNS = Path.home() / 'Library/Application Support/LibraryAtlas/Runs'
# Labels the dossier should no longer write (S001, F-01, P-03, BANK-01, CARD-01).
LABEL = re.compile(r'\b(?:S\d{3}|F-\d{2}|P-\d{2,}|BANK-\d{2}|CARD-\d{2})\b')


def reply_text(reply):
    """The reply's last answer, as the app reads it (`GeminiInteraction.text`)."""
    parts = []
    for step in reversed(reply.get('steps', [])):
        kind = step.get('type')
        if kind == 'thought':
            continue
        if kind != 'model_output':
            if parts:
                break
            continue
        parts.insert(0, ''.join(c.get('text', '') for c in step.get('content', [])
                                if c.get('type') == 'text'))
    return ''.join(parts)


def usage(reply):
    """Tokens, searches and dollars, as the app estimates them (`GeminiInteraction.Usage`)."""
    u = reply.get('usage') or {}
    # Every grounded lookup, Google Maps' included, as the app charges them.
    searches = sum(g.get('count', 0) for g in u.get('grounding_tool_count', []))
    fresh = max(0, u.get('total_input_tokens', 0) - u.get('total_cached_tokens', 0)) \
        + u.get('total_tool_use_tokens', 0)
    written = u.get('total_output_tokens', 0) + u.get('total_thought_tokens', 0)
    cost = (fresh * 4.0 + u.get('total_cached_tokens', 0) * 0.2 + written * 20.0) / 1e6 \
        + searches * 0.014
    pages = sum(1 for s in reply.get('steps', []) if s.get('type') == 'url_context_call')
    return {'input': u.get('total_input_tokens', 0), 'cached': u.get('total_cached_tokens', 0),
            'written': written, 'searches': searches, 'pages': pages, 'cost': cost}


def load(path):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None


def share(answers):
    marked = [a for a in answers if a in ('true', 'false')]
    return f"{100 * marked.count('true') / len(marked):.0f}%" if marked else '—'


def row(run):
    cloud = run / 'cloud'
    dossier = load(cloud / 'dossier.reply.json')
    if not dossier:
        return None
    text = reply_text(dossier)
    used = usage(dossier)
    extra = [load(p) for p in sorted(cloud.glob('building-*.reply.json'))
             + sorted(cloud.glob('research-*.reply.json'))]
    research = [r for r in (load(p) for p in sorted(cloud.glob('research-*.reply.json'))) if r]
    cost = used['cost'] + sum(usage(r)['cost'] for r in extra if r)
    out = {
        'run': run.name[:8],
        'made': (dossier.get('created') or '')[:10],
        'words': len(text.split()),
        'labels': len(LABEL.findall(text)),
        'people researched': len(research),
        'their searches': sum(usage(r)['searches'] for r in research),
        'searches': used['searches'],
        'pages': used['pages'],
        'input k': round(used['input'] / 1000),
        'cached k': round(used['cached'] / 1000),
        'written k': round(used['written'] / 1000),
        'cost $': f"{cost:.2f}",
    }
    quiz = load(cloud / 'quiz.json')
    topics = {}
    if quiz:
        answers = quiz.get('answers', [])
        statements = quiz.get('statements', [])
        out['quiz true'] = share(answers)
        for kind in ('direct', 'inferred', 'surprising'):
            out[kind] = share([a for a, s in zip(answers, statements) if s.get('type') == kind])
        for topic in sorted({s.get('topic', '') for s in statements}):
            picked = [a for a, s in zip(answers, statements) if s.get('topic') == topic]
            topics[topic] = f"{share(picked)} of {len(picked)}"
    return out, topics


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--runs', type=Path, default=RUNS, help='the app\'s runs folder')
    parser.add_argument('--topics', action='store_true', help='True shares by topic too')
    args = parser.parse_args()
    rows = [r for r in (row(run) for run in sorted(args.runs.glob('*'))
                        if (run / 'cloud').is_dir()) if r]
    rows.sort(key=lambda r: r[0]['made'])
    if not rows:
        print('No AI dossiers in', args.runs)
        return
    columns = list(dict.fromkeys(k for r, _ in rows for k in r))
    widths = {c: max(len(c), *(len(str(r.get(c, ''))) for r, _ in rows)) for c in columns}
    print('  '.join(c.ljust(widths[c]) for c in columns))
    for r, topics in rows:
        print('  '.join(str(r.get(c, '')).ljust(widths[c]) for c in columns))
        if args.topics and topics:
            print('    ' + '; '.join(f"{t or 'other'} {v}" for t, v in topics.items()))


if __name__ == '__main__':
    main()
