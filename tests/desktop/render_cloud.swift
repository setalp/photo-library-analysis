// Renders the cloud dossier screens from the made-up run, for looking at by eye.
// Usage: render-cloud <folder>. No network: Google and the engine are fakes.
import AppKit
import SwiftUI

@main struct RenderCloud {
    @MainActor static func main() async throws {
        let out = URL(
            fileURLWithPath: CommandLine.arguments.dropFirst().first ?? ".local/checks/cloud")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        NSApplication.shared.setActivationPolicy(.prohibited)
        let world = FlowWorld()
        defer { world.remove() }
        let cloud = world.model()
        let report = world.run.appendingPathComponent("dossier.md")
        func card() -> some View {
            CloudFinishCard(cloud: cloud, localReport: report).padding(30)
        }

        cloud.prepare(run: world.run, offered: true)
        try await render(card(), 860, 300, out, "1-finish-needs-key")
        _ = await cloud.useKey(Fixture.key)
        try await render(card(), 860, 300, out, "2-finish-ready")

        await cloud.build()
        try await render(CloudSetupView(cloud: cloud), 860, 1000, out, "3-setup")
        try await render(CloudPreviewSheet(cloud: cloud), 760, 620, out, "4-preview")

        world.google.hold = true
        cloud.createDossier()
        await until("the dossier job") {
            world.jobs.current(run: world.run, kind: .dossier)?.state == .running
        }
        try await render(card(), 860, 300, out, "5-finish-running")
        try await render(CloudDossierWindow(cloud: cloud), 1180, 600, out, "6-progress")
        world.google.holdStatements = true
        world.google.hold = false
        await until("the quiz") { cloud.stage == .running(.statements) }
        try await render(CloudDossierWindow(cloud: cloud), 1180, 600, out, "6-progress-quiz")
        world.google.holdStatements = false
        await settle(cloud)
        try await render(card(), 860, 300, out, "7-finish-dossier")
        try await render(CloudDossierWindow(cloud: cloud), 1180, 860, out, "8-dossier")
        try await render(
            CloudDossierText(
                dossier: cloud.dossier!, legend: cloud.legend, selected: .constant(nil)),
            900, 1500, out, "9-dossier-whole")
        try await render(
            CloudWhosWho(
                dossier: cloud.dossier!, legend: cloud.legend, selected: .constant("BANK-01")),
            290, 700, out, "10-whos-who")

        for i in 0..<7 { cloud.answer(i, i == 3 ? .unsure : .yes) }
        try await render(card(), 860, 300, out, "11-finish-quiz")
        try await render(CloudQuizView(cloud: cloud), 1180, 860, out, "12-quiz")
        for i in 7..<100 { cloud.answer(i, i % 9 == 0 ? .no : .yes) }
        try await render(card(), 860, 300, out, "13-finish-scored")
        try await render(
            CloudScoreView(quiz: cloud.quiz!, legend: cloud.legend), 1180, 1300, out, "14-score")
        print(out.path)
    }

    @MainActor static func render<V: View>(
        _ view: V, _ width: CGFloat, _ height: CGFloat, _ folder: URL, _ name: String
    ) async throws {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: width, height: height), styleMask: [.titled],
            backing: .buffered, defer: false)
        let host = NSHostingView(
            rootView: view.frame(width: width, height: height)
                .background(Color(nsColor: .windowBackgroundColor))
                .environment(\.colorScheme, .light))
        window.contentView = host
        window.orderBack(nil)
        try await Task.sleep(for: .milliseconds(700))
        host.layoutSubtreeIfNeeded()
        guard let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds) else {
            throw CocoaError(.fileWriteUnknown)
        }
        host.cacheDisplay(in: host.bounds, to: bitmap)
        guard let png = bitmap.representation(using: .png, properties: [:]) else {
            throw CocoaError(.fileWriteUnknown)
        }
        try png.write(to: folder.appendingPathComponent("\(name).png"))
        window.orderOut(nil)
    }
}
