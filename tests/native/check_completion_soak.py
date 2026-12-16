#!/usr/bin/env python3
"""Exercise the real completion-first pipeline with repeated public timing fixtures.
This is runtime/recovery evidence, not an independent semantic quality benchmark.
"""
import argparse, hashlib, json, os, signal, sqlite3, struct, subprocess, time, zipfile, zlib
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--model',type=Path,required=True)
p.add_argument('--analysis-assets',type=Path,help='Prepared shared assets; required unless --resume-work is given')
p.add_argument('--images',type=Path,required=True)
p.add_argument('--output',type=Path,required=True)
p.add_argument('--copies',type=int,default=5)
p.add_argument('--resume-work',type=Path)
p.add_argument('--no-inject',action='store_true')
p.add_argument('--names',default='two_people.jpg,building.jpg,messi5.jpg,sudoku.png,page.png,day1.png,day2.png,ticket.png')
p.add_argument('--once-names',default='',help='Additional quality fixtures included once, alongside the repeated timing fixtures')
p.add_argument('--percent',type=float,default=100)
p.add_argument('--inject-after',type=int,default=5)
p.add_argument('--after-run',type=Path)
p.add_argument('--stop-resume-after',type=int,help='Stop once after this many completed images, then resume the same durable workspace')
a=p.parse_args();root=Path(__file__).resolve().parents[2]
a.output.mkdir(parents=True,exist_ok=False)
if a.after_run:
    print(json.dumps({'waiting_for_run':str(a.after_run)}),flush=True)
    while True:
        db=sqlite3.connect(f'file:{a.after_run}/atlas.sqlite3?mode=ro',uri=True,timeout=2)
        state=json.loads(db.execute("SELECT value FROM state WHERE key='fresh_pipeline'").fetchone()[0]);db.close()
        if state['state'] in ('complete','complete_with_errors','complete_with_gaps','budget_exhausted'): break
        if state['state']=='needs_attention':raise SystemExit('Preceding run needs attention; refusing to start another model workload')
        time.sleep(10)
images=a.names.split(',')
once=[name for name in a.once_names.split(',') if name]
if set(images)&set(once) or len(set(images+once))!=len(images+once):raise SystemExit('Fixture names must be distinct')
images+=once
photo_count=sum(1 if name in once else a.copies for name in images)
archive=a.output/'public-timing-fixtures.zip'
if not a.resume_work:
    with zipfile.ZipFile(archive,'w',compression=zipfile.ZIP_DEFLATED) as z:
        for cycle in range(a.copies):
            for name in images:
                if cycle>0 and name in once:continue
                data=(a.images/name).read_bytes()
                tag=f'Atlas repeated timing fixture {cycle}'.encode()
                if name.endswith('.png'):
                    chunk=b'tEXt'+b'Comment\0'+tag
                    data=data[:-12]+struct.pack('>I',len(chunk)-4)+chunk+struct.pack('>I',zlib.crc32(chunk))+data[-12:]
                else:
                    # JPEG comment, after SOI, changes content identity without changing pixels.
                    data=data[:2]+b'\xff\xfe'+struct.pack('>H',len(tag)+2)+tag+data[2:]
                z.writestr(f'{cycle:02d}-{name}',data)
        z.writestr('ignored-video.mp4',b'Not a decodable video. Must never be opened by a worker.')
        z.writestr('ignored-video.mp4.json',b'Invalid video sidecar: must be skipped.')
work=a.resume_work or a.output/'run'
engine=root/'target/release/library-atlas'
resume_command=[str(engine),'--work',str(work),'run-pilot','--percent',str(a.percent),'--native-worker',str(root/'.local/bin/AtlasNative'),'--inference-worker',str(root/'.local/bin/AtlasInference'),'--model',str(a.model)]
if not a.resume_work and not a.analysis_assets:p.error('--analysis-assets is required for a fresh run')
command=resume_command+([] if a.resume_work else ['--analysis-assets',str(a.analysis_assets.resolve()),str(archive)])
manifest={'resumed_workspace':str(a.resume_work) if a.resume_work else None,'started':time.time(),'images':images,'repetitions':a.copies,'percent':a.percent,'note':'Repeated public fixtures exercise timing, memory and recovery, not independent accuracy. All selected photos run through the primary controller.','engine_sha256':hashlib.sha256(engine.read_bytes()).hexdigest(),'inference_sha256':hashlib.sha256((root/'.local/bin/AtlasInference').read_bytes()).hexdigest()}
manifest['per_image_repetitions']={name:1 if name in once else a.copies for name in images}
manifest['photos']=photo_count
(a.output/'experiment.json').write_text(json.dumps(manifest,indent=2))
started=time.monotonic();injected=False;samples=[];saved_before={};stop_resumed=False;process=None
def stop_diagnostic(signum, frame):
    if process is not None and process.poll() is None:process.terminate()
    raise SystemExit(128+signum)
signal.signal(signal.SIGTERM,stop_diagnostic)
signal.signal(signal.SIGINT,stop_diagnostic)
if not a.resume_work:
    # This harness supplies only constructed timing fixtures.
    with (a.output/'face-review.json').open('w') as review, (a.output/'progress.jsonl').open('w') as errors:
        subprocess.run(['/usr/bin/caffeinate', '-i', *command], stdout=review, stderr=errors, check=True)
    if json.loads((a.output/'face-review.json').read_text())['plan']['state'] != 'awaiting_face_review':
        raise SystemExit('Fixture run did not reach its face review checkpoint')
    # Continue needs exactly one person marked "This is me".
    people=json.loads(subprocess.run([str(engine),'--work',str(work),'people'],capture_output=True,text=True,check=True).stdout)
    if not people:raise SystemExit('Fixture run shows no person to mark as "This is me"')
    subprocess.run([str(engine),'--work',str(work),'feedback','owner','--json',json.dumps({'person':people[0]['id']})],capture_output=True,check=True)
    command = resume_command + ['--finish-face-review']
with (a.output/'result.json').open('w') as output,(a.output/'progress.jsonl').open('a') as errors:
    process=subprocess.Popen(command,stdout=output,stderr=errors,start_new_session=True)
    sleep_guard=subprocess.Popen(['/usr/bin/caffeinate','-i','-w',str(process.pid)])
    print(json.dumps({'started_pid':process.pid,'photos':photo_count}),flush=True)
    while process.poll() is None:
        sample={'elapsed_seconds':round(time.monotonic()-started,1)}
        try:
            db=sqlite3.connect(f'file:{work}/atlas.sqlite3?mode=ro',uri=True,timeout=2)
            sample['stage']=json.loads(db.execute("SELECT value FROM state WHERE key='fresh_pipeline'").fetchone()[0])['stage']
            sample['running_images']=db.execute("SELECT count(*) FROM visual_jobs WHERE phase='observe' AND status='running'").fetchone()[0]
            sample['observed']=db.execute("SELECT count(*) FROM visual_jobs WHERE phase='observe' AND status='done'").fetchone()[0]
            db.close()
        except sqlite3.Error: pass
        children=subprocess.run(['pgrep','-P',str(process.pid)],capture_output=True,text=True).stdout.split()
        sample['processes']=subprocess.run(['ps','-o','pid=,rss=,%cpu=,comm=','-p',','.join([str(process.pid)]+children)],capture_output=True,text=True).stdout
        sample['swap']=subprocess.run(['sysctl','-n','vm.swapusage'],capture_output=True,text=True).stdout.strip()
        sample['pressure']=subprocess.run(['sysctl','-n','kern.memorystatus_vm_pressure_level'],capture_output=True,text=True).stdout.strip()
        if not a.no_inject and not injected and sample.get('observed',0)>=a.inject_after and sample.get('stage')=='observe' and sample.get('running_images',0)>0:
            for child in children:
                comm=subprocess.run(['ps','-o','comm=','-p',child],capture_output=True,text=True).stdout.strip()
                if comm.endswith('/AtlasInference'):
                    os.kill(int(child),signal.SIGKILL);injected=True;sample['injected_worker_death']=int(child)
                    print(json.dumps({'injected_worker_death':int(child),'observed':sample['observed']}),flush=True)
                    break
        samples.append(sample)
        with (a.output/'resources.jsonl').open('a') as out: out.write(json.dumps(sample)+'\n')
        if a.stop_resume_after is not None and not stop_resumed and sample.get('observed',0)>=a.stop_resume_after and sample.get('stage')=='observe' and sample.get('running_images',0)>0:
            process.terminate();process.wait(timeout=20);sleep_guard.wait(timeout=10)
            db=sqlite3.connect(f'file:{work}/atlas.sqlite3?mode=ro',uri=True,timeout=2)
            saved_before={job:[attempts,hashlib.sha256(body.encode()).hexdigest()] for job,attempts,body in db.execute("SELECT id,attempts,body FROM visual_jobs WHERE status='done'")};db.close()
            (a.output/'before-resume.json').write_text(json.dumps(saved_before,indent=2)+'\n')
            process=subprocess.Popen(resume_command,stdout=output,stderr=errors,start_new_session=True)
            sleep_guard=subprocess.Popen(['/usr/bin/caffeinate','-i','-w',str(process.pid)])
            stop_resumed=True
            print(json.dumps({'resumed_pid':process.pid,'saved_completed_jobs':len(saved_before)}),flush=True)
        time.sleep(15)
    sleep_guard.wait(timeout=10)
summary={'seconds':round(time.monotonic()-started,1),'returncode':process.returncode,'worker_death_injected':injected,'stop_resumed':stop_resumed,'resource_samples':len(samples)}
if saved_before:
    db=sqlite3.connect(f'file:{work}/atlas.sqlite3?mode=ro',uri=True,timeout=2)
    saved_after={job:[attempts,hashlib.sha256(body.encode()).hexdigest()] for job,attempts,body in db.execute("SELECT id,attempts,body FROM visual_jobs WHERE status='done'")};db.close()
    summary['completed_checkpoints_preserved']=all(saved_after.get(job)==value for job,value in saved_before.items())
    summary['preserved_checkpoint_count']=len(saved_before)
try:
    result=json.loads((a.output/'result.json').read_text());plan=result['plan']
    summary.update(state=plan['state'],completed=plan['completed'],recoveries=len(plan['recoveries']),observe=plan['outcomes']['observe']['successful'],documents=plan['outcomes']['documents']['state'],reconcile=plan['outcomes']['reconcile']['state'])
except (ValueError,KeyError): pass
summary['passed'] = (summary['returncode'] == 0 and summary.get('state') == 'complete'
    and summary.get('documents') == 'complete' and summary.get('reconcile') == 'complete'
    and (not a.stop_resume_after or (summary['stop_resumed'] and summary.get('completed_checkpoints_preserved') is True))
    and (a.no_inject or summary['worker_death_injected']))
(a.output/'summary.json').write_text(json.dumps(summary,indent=2)+'\n');print(json.dumps(summary),flush=True)
raise SystemExit(0 if summary['passed'] else (process.returncode or 1))
