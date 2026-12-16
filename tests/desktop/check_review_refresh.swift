import AppKit
import Combine
import Foundation
import SwiftUI
import ImageIO

@main struct CheckReviewRefresh {
    @MainActor static func until(_ condition:() -> Bool) async throws {
        let deadline=Date().addingTimeInterval(10)
        while !condition() {
            precondition(Date()<deadline,"Timed out waiting for review state")
            try await Task.sleep(for:.milliseconds(20))
        }
    }
    @MainActor static func main() async throws {
        let fatalStarted=Date()
        let fatal=await Task.detached {
            Runner().run(executable:URL(fileURLWithPath:"/usr/bin/python3"),arguments:["-c","import os,subprocess,signal; os.setpgrp(); subprocess.Popen(['sleep','30']); os.kill(os.getpid(),signal.SIGKILL)"]) {_ in}
        }.value
        precondition(fatal.status==9 && Date().timeIntervalSince(fatalStarted)<5,"Engine death leaked a worker or blocked pipe drainage")
        let root=FileManager.default.temporaryDirectory.appendingPathComponent("atlas-review-\(UUID().uuidString)")
        defer {try? FileManager.default.removeItem(at:root)}
        let engine=root.appendingPathComponent("Engine/library-atlas")
        try FileManager.default.createDirectory(at:engine.deletingLastPathComponent(),withIntermediateDirectories:true)
        let script = #"""
#!/usr/bin/python3
import json,pathlib,sys,time
root=pathlib.Path(sys.argv[2]);command=sys.argv[3]
with (root/'calls').open('a') as log:log.write(command+'\n')
def people():
 label=(root/'name').read_text() if (root/'name').exists() else 'Before'
 return [{'id':str(i),'label':label if i==0 else None,'owner':False,'distinct_assets':1,'different_from':[],
          'faces':[{'id':'face'+str(i),'asset':'asset'+str(i),'thumbnail':''}]} for i in range(900) if str(i) not in ((root/'hidden').read_text().splitlines() if (root/'hidden').exists() else [])]
if command=='people':
 if (root/'faces-pending').exists():sys.stderr.write(json.dumps({'error':'Finish face scouting before reviewing identities'})+'\n');sys.exit(1)
 records=people()
 if (root/'block-people').exists():
  (root/'block-people').unlink();(root/'people-started').touch()
  while not (root/'release-people').exists():time.sleep(.02)
 print(json.dumps(records))
elif command=='feedback':
 body=json.loads(sys.argv[6])
 if sys.argv[4]=='hide':
  time.sleep(.3)
  if (root/'fail-hide').exists():sys.stderr.write('Deliberate ignore failure');sys.exit(1)
  ids=body['people'] if 'people' in body else [body['person']]
  with (root/'hide-batches').open('a') as log:log.write(json.dumps(ids)+'\n')
  with (root/'hidden').open('a') as f:f.write('\n'.join(ids)+'\n')
  print('{}');sys.exit(0)
 assert sys.argv[4]=='review_person' and body['keep']=='0' and body['remove']==[] and body['owner'] is False
 if body['label']=='fail':sys.stderr.write('Deliberate save failure');sys.exit(1)
 (root/'name').write_text(body['label']);print('{}')
elif command=='status':print('{"excluded_ids":[]}')
elif command=='pilot-status':print('{"available":false}')
else:print('{}')
"""#
        try script.write(to:engine,atomically:true,encoding:.utf8)
        try FileManager.default.setAttributes([.posixPermissions:0o755],ofItemAtPath:engine.path)
        let model=AtlasModel(resources:root,loadArguments:false)
        model.workspace=root
        // People can be edited only while the run waits at the review.
        precondition(!model.canReviewPeople)
        model.pilotState = .awaitingFaceReview
        model.analysisActive=true
        model.busy=true
        var publications=0
        let observer=model.$people.dropFirst().sink {_ in publications += 1}
        await model.refresh()
        precondition(model.people.count==900 && publications==1,"People must publish once, not once per group")
        // A refresh requested while one is in flight is queued, never dropped.
        let marker={(name:String) in root.appendingPathComponent(name)}
        try Data().write(to:marker("block-people"))
        let inFlight=Task {await model.refresh()}
        try await until {FileManager.default.fileExists(atPath:marker("people-started").path)}
        try "Queued".write(to:marker("name"),atomically:true,encoding:.utf8)
        await model.refresh()
        try Data().write(to:marker("release-people"))
        await inFlight.value
        precondition(model.people.first {$0.id=="0"}?.label=="Queued","A refresh requested mid-refresh was dropped")
        for name in ["people-started","release-people","name"] {try? FileManager.default.removeItem(at:marker(name))}
        await model.refresh()
        publications=1
        try Data().write(to:root.appendingPathComponent("block-people"))
        let staleRead=Task {try await model.refreshPeople()}
        try await until {FileManager.default.fileExists(atPath:root.appendingPathComponent("people-started").path)}
        precondition(model.canReview,"Background read disabled review")
        model.openPersonReview(model.people.first(where:{$0.id=="0"})!)
        model.savePersonReview(keep: "0", merging: [], name: "After", owner: false)
        try await until {!model.reviewBusy}
        precondition(model.people.first(where:{$0.id=="0"})?.label=="After")
        precondition(model.personToEdit==nil && model.reviewNotice=="Changes saved.")
        precondition(publications==2 && model.canReview)
        try Data().write(to:root.appendingPathComponent("release-people"))
        try await staleRead.value
        precondition(model.people.first(where:{$0.id=="0"})?.label=="After", "Stale people read replaced newer feedback")
        precondition(publications==2,"Stale read republished people")
        model.openPersonReview(model.people.first(where:{$0.id=="0"})!)
        model.savePersonReview(keep: "0", merging: [], name: "fail", owner: false)
        try await until {!model.reviewBusy}
        precondition(model.personToEdit != nil && model.error?.contains("Deliberate save failure")==true)
        precondition(model.people.first(where:{$0.id=="0"})?.label=="After")
        withExtendedLifetime(observer) {}
        var delivery=ProgressDelivery(), delivered=0
        for i in 0..<80000 {
            if delivery.accepts("{\"stage\":\"import\",\"completed\":\(i),\"total\":80000}",at:Double(i)/8000) {delivered+=1}
        }
        precondition(delivered<=41,"Import floods the main actor")
        precondition(delivery.accepts("{\"stage\":\"import\",\"completed\":80000,\"total\":80000}",at:10))
        precondition(delivery.accepts("{\"stage\":\"next\",\"completed\":0,\"total\":1}",at:10))
        var reviewChanges=0
        let reviewObserver=model.faceReview.objectWillChange.sink {reviewChanges += 1}
        for i in 0..<100 {model.pilotPhaseFraction=Double(i)/100}
        precondition(reviewChanges==0,"Inference progress invalidated the face picker")
        model.reviewBusy=true
        precondition(model.faceReview.busy && !model.faceReview.allowed)
        model.reviewBusy=false
        precondition(!model.faceReview.busy && model.faceReview.allowed)
        var primary=model.people[0]
        primary.differentFrom=[model.people[1].id]
        let bestOther = model.people[4].id
        let index=MergeBrowseIndex(people:model.people,primary:primary,
                                  recommendedIDs:[model.people[1].id,model.people[2].id,model.people[2].id],
                                  rankedIDs:[model.people[2].id,bestOther,model.people[3].id])
        precondition(index.eligible.count==898 && index.recommended.map(\.id)==[model.people[2].id])
        precondition(index.other.count==897 && index.search("Unnamed").allSatisfy{$0.label==nil})
        precondition(index.other.first?.id == bestOther && index.search("Unnamed")[1].id == bestOther)
        var frequent = model.people[3]
        frequent.distinctAssets = 50
        let named = model.people[0]
        precondition(ReviewData.reviewPriority([named,model.people[1],frequent]).first?.id == frequent.id)
        precondition(ReviewData.mainGroup(in: [frequent,named])?.id == named.id)
        var newlyNamed = frequent
        newlyNamed.label = "Recently named"
        var owner = model.people[1]
        owner.owner = true
        precondition(ReviewData.namedGroups([named, newlyNamed, owner], recent: newlyNamed.id).map(\.id)
                     == [owner.id, newlyNamed.id, named.id])
        _ = NSApplication.shared
        func card(_ selected:Bool)->MergeGroupCard {
            MergeGroupCard(person:primary,preferredFace:nil,selected:selected,incompatible:false,enabled:true,toggle:{},reject:{},hide:{})
        }
        precondition(card(false)==card(false) && card(false) != card(true))
        let hosting=NSHostingView(rootView:card(false).frame(width:230))
        let beforeSize=hosting.fittingSize
        hosting.rootView=card(true).frame(width:230)
        let afterSize=hosting.fittingSize
        var cardTimes:[Double]=[]
        for i in 0..<120 {
            let start=ProcessInfo.processInfo.systemUptime
            hosting.rootView=card(i%2==0).frame(width:230)
            _ = hosting.fittingSize
            cardTimes.append((ProcessInfo.processInfo.systemUptime-start)*1000)
        }
        cardTimes.sort()
        print("Merge-card selection/layout: median \(cardTimes[60]) ms, p95 \(cardTimes[114]) ms; progress delivered \(delivered)/80000 updates")
        precondition(beforeSize==afterSize,"Selecting a card changed the grid row size")
        let bitmap=CGContext(data:nil,width:8,height:8,bitsPerComponent:8,bytesPerRow:32,space:CGColorSpaceCreateDeviceRGB(),bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue)!
        let image=bitmap.makeImage()!,bytes=NSMutableData()
        let destination=CGImageDestinationCreateWithData(bytes,"public.png" as CFString,1,nil)!
        CGImageDestinationAddImage(destination,image,nil)
        precondition(CGImageDestinationFinalize(destination))
        let face=Person.Face(id:"thumbnail-fixture",asset:"fixture",thumbnail:(bytes as Data).base64EncodedString())
        let decoded=await FaceThumbnailCache.shared.image(for:face)
        let cached=await FaceThumbnailCache.shared.image(for:face)
        precondition(decoded?.width==8 && decoded === cached,"Decoded thumbnail was not reused")
        // Dismissing a candidate keeps the primary review open and removes the
        // candidate from the graph and even a stale list of recommendations.
        model.error=nil
        model.personToEdit=model.people[1]
        let hidden=model.people[0]
        let secondHidden = model.people[2]
        let readsBefore = try String(contentsOf:root.appendingPathComponent("calls"),encoding:.utf8)
            .split(separator:"\n").count { $0 == "people" }
        model.hidePerson(hidden)
        model.hidePerson(secondHidden)
        precondition(model.savingIgnores && model.canReviewPeople && !model.faceReview.canSave)
        precondition(!model.people.contains(where: { [hidden.id, secondHidden.id].contains($0.id) }))
        precondition(!FileManager.default.fileExists(atPath:root.appendingPathComponent("hidden").path))
        try await until {!model.savingIgnores}
        let readsAfter = try String(contentsOf:root.appendingPathComponent("calls"),encoding:.utf8)
            .split(separator:"\n").count { $0 == "people" }
        // Optimistic batch saves do not trigger redundant people reads.
        precondition(readsAfter <= readsBefore + 1)
        let batches = try String(contentsOf:root.appendingPathComponent("hide-batches"),encoding:.utf8)
            .split(separator:"\n").map { try JSONDecoder().decode([String].self, from: Data($0.utf8)) }
        precondition(batches == [[hidden.id, secondHidden.id]])
        precondition(model.personToEdit?.id=="1","Hiding a candidate closed the primary review")
        precondition(!model.people.contains(where:{$0.id==hidden.id}))
        let afterHide=MergeBrowseIndex(people:model.people,primary:model.personToEdit,recommendedIDs:[hidden.id])
        precondition(afterHide.recommended.isEmpty && afterHide.byID[hidden.id]==nil)
        let failing = model.people.first(where: { $0.id != model.personToEdit?.id })!
        try Data().write(to:root.appendingPathComponent("fail-hide"))
        model.hidePerson(failing)
        precondition(!model.people.contains(where: { $0.id == failing.id }))
        try await until {!model.savingIgnores && model.error?.contains("Deliberate ignore failure")==true}
        precondition(model.people.contains(where: { $0.id == failing.id }), "Failed ignore did not restore its group")
        try FileManager.default.removeItem(at:root.appendingPathComponent("fail-hide"))
        model.hidePerson(model.personToEdit!)
        try await until {!model.savingIgnores}
        precondition(model.personToEdit==nil,"Hiding the primary person left a stale review open")
        withExtendedLifetime(reviewObserver) {}
        // A normal startup wait is temporary review availability, not a sticky
        // error. Recovery must not clear an unrelated failed-save message.
        let waiting="{\"error\":\"Finish face scouting before reviewing identities\"}\n"
        model.error=waiting
        try Data().write(to:root.appendingPathComponent("faces-pending"))
        await model.refresh()
        precondition(model.faceReviewPending && !model.canReviewPeople && model.canReview)
        precondition(model.error==nil && model.faceReview.error==nil && !model.faceReview.allowed)
        try FileManager.default.removeItem(at:root.appendingPathComponent("faces-pending"))
        model.error=waiting
        await model.refresh()
        precondition(!model.faceReviewPending && model.canReviewPeople && model.faceReview.allowed && model.error==nil)
        model.error="Deliberate save failure"
        await model.refresh()
        precondition(model.error=="Deliberate save failure","Successful refresh hid a real save error")
        precondition(!IdentityReviewAvailability.isWaiting("Another failure: Finish face scouting before reviewing identities"))
        print("Startup review passed: pending discovery is neutral; review recovers and clears only its obsolete warning; genuine save errors remain visible.")
        print("Review refresh passed: 900 groups publish once; save completes during a blocked people read; review stays enabled; stale results rejected; failed save keeps dialog.")
        print("Card rendering passed: progress does not notify picker; cached suggestions preserve filtering; selecting a card preserves its measured size; decoded thumbnails are reused.")
    }
}
