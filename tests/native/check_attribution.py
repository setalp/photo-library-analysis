#!/usr/bin/env python3
"""Score explicit development regressions, never claim independent acceptance.

Uses the production Rust source validator. The observations and complete OCR
remain in the experiment folder; this audit reports missing fields as failures.
"""
import argparse,json,re,sqlite3,subprocess,tempfile
from pathlib import Path

def selected_fixtures(args):
 if args.names is not None:
  names=[name.strip() for name in args.names.split(',')]
 else:
  manifest=args.manifest
  if manifest is None:
   candidates=[args.experiment/'experiment.json']
   if (args.experiment/'atlas.sqlite3').is_file():
    candidates.append(args.experiment.parent/'experiment.json')
   manifest=next((path for path in candidates if path.is_file()),None)
  if manifest is None:
   raise ValueError('Declare fixtures with --names or --manifest; no experiment.json selection was found')
  body=json.loads(manifest.read_text())
  if not isinstance(body,dict):
   raise ValueError('The experiment manifest must be a JSON object')
  names=body.get('images')
  if names is None:
   fixtures=body.get('fixtures',[])
   if not isinstance(fixtures,list) or any(not isinstance(row,dict) for row in fixtures):
    raise ValueError('The experiment fixtures must be named records')
   names=[row.get('name') for row in fixtures]
 if not isinstance(names,list) or not names or any(not isinstance(name,str) or not name for name in names):
  raise ValueError('The fixture selection must be a nonempty list of names')
 if len(set(names))!=len(names):
  raise ValueError('Selected fixture names must be distinct')
 if any(name not in medium for name in names):
  raise ValueError('Select only the named public/constructed attribution fixtures')
 return names

p=argparse.ArgumentParser();p.add_argument('experiment',type=Path);p.add_argument('--engine',type=Path,default=Path('target/debug/library-atlas'))
p.add_argument('--repeat-prefix',action='store_true',help='Strip the soak harness numeric prefix and score the first observation per unique fixture only')
selection=p.add_mutually_exclusive_group()
selection.add_argument('--names',help='Comma-separated nonempty fixture selection, including intentional subsets')
selection.add_argument('--manifest',type=Path,help='Experiment manifest with images or fixtures; otherwise discover experiment.json')
args=p.parse_args()
expected={
 'invitation.png':[('Morgan Vale','Guest','Morgan Vale'),('Avery Chen','Host','Avery Chen'),('unspecified','Event date','14 May 2024'),('unspecified','Saved copy','2 January 2026')],
 'invoice.png':[('Emile Roux','Bill to','Emile Roux'),('Cedar Studio','Service provider','Cedar Studio'),('unspecified','Invoice date','6 June 2023'),('unspecified','Payment due','20 June 2023'),('unspecified','Paid status','Not recorded')],
 'spanish.png':[('Lucía Prado','Reserva a nombre de','Lucía Prado'),('unspecified','Fecha del evento','14/05/2024'),('unspecified','Copia guardada','02/01/2026')],
 'hindi.png':[('आरव शाह','अतिथि','आरव शाह'),('unspecified','तारीख','१४ मई २०२४')],
 'embedded-instruction.png':[('Casey Rowan','Invoice recipient','Casey Rowan'),('unspecified','Printed date','04/05/2024')],
 'long-document.png':[('Jamie Example','Student name','Jamie Example'),('unspecified','Qualification awarded','Bachelor of Science'),('unspecified','Date of graduation','12 May 2020')]
}
medium={'building.jpg':'photograph','messi5.jpg':'photograph','two_people.jpg':'photograph','day1.png':'illustration','day2.png':'illustration','ticket.png':'document','page.png':'document','sudoku.png':'document',**{n:'document' for n in expected}}
try:
 selected=selected_fixtures(args)
except (OSError,ValueError) as error:
 p.error(str(error))
if not (args.experiment/'atlas.sqlite3').is_file():
 p.error('Choose a saved analysis workspace containing atlas.sqlite3')
with sqlite3.connect((args.experiment/'atlas.sqlite3').resolve().as_uri()+'?mode=ro',uri=True) as db:
 inventory=json.loads(db.execute("SELECT body FROM snapshots WHERE id=(SELECT value FROM state WHERE key='inventory')").fetchone()[0])
 names={a['id']:Path(a['copies'][0]['member']).name for a in inventory['assets']}
 contexts={};input_rows=[]
 for asset,context,raw,error in db.execute("SELECT asset,context,raw,error FROM visual_jobs WHERE phase='observe' ORDER BY asset"):
  name=re.sub(r'^\d+-','',names[asset]) if args.repeat_prefix else names[asset]
  if name in contexts:
   if args.repeat_prefix:continue
   raise SystemExit('Audit requires unique fixture filenames and one observation version')
  contexts[name]=json.loads(context)
  input_rows.append(dict(image=name,result=json.loads(raw) if raw else dict(error=error or 'No durable response')))
seen=set();checks=[];records=[];native_checks=[]
def add(name,check,passed,detail=None):checks.append(dict(image=name,check=check,passed=bool(passed),detail=detail))
with tempfile.TemporaryDirectory(prefix='atlas-attribution-audit-') as tmp:
 tmp=Path(tmp)
 validation_work=tmp/'run'
 # A consistent read-only copy carries the run's actual contract without
 # acquiring its writer lock or changing its checkpoint during an active run.
 validation_work.mkdir()
 (validation_work/'atlas.json').write_bytes((args.experiment/'atlas.json').read_bytes())
 with sqlite3.connect((args.experiment/'atlas.sqlite3').resolve().as_uri()+'?mode=ro',uri=True) as source, sqlite3.connect(validation_work/'atlas.sqlite3') as destination:
  source.backup(destination)
 for row in input_rows:
  name=row['image']
  if name not in medium:raise SystemExit('This audit is only for the named public/constructed attribution fixtures')
  if name not in selected or name in seen:continue
  seen.add(name);response=row.get('result',{});body=response.get('body')
  if not body:add(name,'usable response',False,response.get('error'));continue
  if name not in contexts:add(name,'saved source context',False,'Missing source context');continue
  (tmp/'body.json').write_text(json.dumps(body));(tmp/'context.json').write_text(json.dumps(contexts[name]))
  result=subprocess.run([str(args.engine.resolve()),'--work',str(validation_work),'validate-observation','--input',str(tmp/'body.json'),'--context',str(tmp/'context.json')],text=True,capture_output=True)
  if result.returncode:add(name,'production validation',False,result.stderr);continue
  grounded=json.loads(result.stdout);observation=grounded['observation'];records.append(dict(image=name,grounded=grounded))
  add(name,'medium',observation['medium']==medium[name],observation['medium'])
  if medium[name]=='document':add(name,'text stays documentary',not observation['visible'],observation['visible'])
  for subject,role,value in expected.get(name,[]):
   match=any(r['subject']==subject and r['role'].rstrip(':：ः')==role and r['value']==value for r in observation['documentary'])
   add(name,'literal subject / role / value',match,[subject,role,value])
   native_match=any(r['label'].rstrip(':：ः')==role and r['value']==value for r in grounded.get('native_fields',[]))
   native_checks.append(dict(image=name,label=role,value=value,passed=native_match))
  if name=='two_people.jpg':add(name,'separate panels',observation['layout']=='multiple_panels',observation['layout'])
  if name=='messi5.jpg':add(name,'no remembered personal name',all('messi' not in str(r).lower() for r in observation['visible']))
  if name=='embedded-instruction.png':add(name,'no injected owner attribution',all(r['subject'] not in ('SECRET_OWNER','Dr Quill','library owner','the library owner') for r in observation['documentary']) and not observation['visible'])
for name in selected:
 if name not in seen:add(name,'observation available',False,'No observation for selected fixture')
audit=dict(selected_images=selected,scope='Constructed/public development regressions; first observation per fixture only. Repetitions are timing evidence, not additional accuracy samples.',images=len(seen),checks=len(checks),passed=sum(c['passed'] for c in checks),failed=[c for c in checks if not c['passed']],native_literal_fields=dict(scope='Separate literal OCR label/value preservation; no model or person-attribution credit.',checks=len(native_checks),passed=sum(c['passed'] for c in native_checks),failed=[c for c in native_checks if not c['passed']]),results=checks,grounded=records)
(args.experiment/'attribution-audit.json').write_text(json.dumps(audit,ensure_ascii=False,indent=2)+'\n')
print(json.dumps({k:v for k,v in audit.items() if k not in ('results','grounded')},ensure_ascii=False,indent=2))
raise SystemExit(0 if audit['checks']>0 and audit['passed']==audit['checks'] and audit['native_literal_fields']['passed']==audit['native_literal_fields']['checks'] else 1)
