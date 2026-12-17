import SwiftUI

/// Five statements a page. Every answer is saved the moment it is given.
/// The last answer opens the score at once (in the dossier window), so the last page needs
/// no button of its own.
struct CloudQuizView: View {
    @ObservedObject var cloud: CloudModel
    @State private var page = 0

    var body: some View {
        if let quiz = cloud.quiz {
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Is this true about you?").font(.title2.weight(.semibold))
                    Text(
                        "Page \(page + 1) of \(quiz.pages) · \(quiz.answered) of \(quiz.statements.count) answered. Answer from memory; every answer is saved at once."
                    )
                    .foregroundStyle(.secondary)
                }
                .padding(24)
                ScrollView {
                    VStack(alignment: .leading, spacing: 18) {
                        ForEach(indices(quiz), id: \.self) { index in
                            StatementRow(
                                number: index + 1,
                                text: cloud.legend?.fill(quiz.statements[index].text)
                                    ?? quiz.statements[index].text,
                                answer: quiz.answers[index]
                            ) { cloud.answer(index, $0) }
                        }
                    }
                    .padding(.horizontal, 24)
                    .frame(maxWidth: 760, alignment: .leading)
                }
                Divider()
                HStack {
                    Button("Back") { page -= 1 }.disabled(page == 0)
                    Spacer()
                    if page + 1 < quiz.pages {
                        Button("Next") { page += 1 }
                            .buttonStyle(.borderedProminent)
                            .keyboardShortcut(.defaultAction)
                    } else {
                        Text("Your score shows once every statement is answered.")
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, 24).padding(.vertical, 12)
            }
            .onAppear { page = min(quiz.resumePage, quiz.pages - 1) }
        }
    }

    private func indices(_ quiz: CloudQuiz) -> [Int] {
        let start = page * CloudQuiz.pageSize
        return Array(start..<min(start + CloudQuiz.pageSize, quiz.statements.count))
    }
}

private struct StatementRow: View {
    let number: Int
    let text: String
    let answer: CloudQuiz.Answer?
    let choose: (CloudQuiz.Answer) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text("\(number).").monospacedDigit().foregroundStyle(.secondary)
                Text(text).font(.body).fixedSize(horizontal: false, vertical: true)
            }
            Picker(
                "Answer to statement \(number): \(text)",
                selection: Binding(get: { answer }, set: { $0.map(choose) })
            ) {
                Text("True").tag(CloudQuiz.Answer?.some(.yes))
                Text("False").tag(CloudQuiz.Answer?.some(.no))
                Text("Not sure").tag(CloudQuiz.Answer?.some(.unsure))
            }
            .labelsHidden().pickerStyle(.segmented).fixedSize()
            .padding(.leading, 30)
        }
    }
}

/// "87 of 100 statements were true", with the breakdown and Gemini's reasons.
struct CloudScoreView: View {
    let quiz: CloudQuiz
    let legend: CloudLegend?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("\(quiz.count(.yes)) of \(quiz.statements.count) statements were true")
                        .font(.largeTitle.weight(.bold))
                    Text("False: \(quiz.count(.no)) · Not sure: \(quiz.count(.unsure))")
                        .font(.title3).foregroundStyle(.secondary)
                    Text(
                        "Gemini chose these statements itself, from the evidence that was sent and its own dossier."
                    )
                    .foregroundStyle(.secondary)
                    if quiz.dropped > 0 {
                        Text(
                            "\(quiz.dropped) statements broke the rules even after asking once for replacements and were left out, so the score is out of \(quiz.statements.count)."
                        )
                        .foregroundStyle(.orange)
                    }
                }
                HStack(alignment: .top, spacing: 40) {
                    table("By type", quiz.breakdown(\.type))
                    table("By topic", quiz.breakdown(\.topic))
                }
                Text("Every statement").font(.title3.weight(.semibold)).padding(.top, 8)
                ForEach(Array(quiz.statements.enumerated()), id: \.offset) { index, row in
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text(mark(quiz.answers[index])).frame(width: 64, alignment: .leading)
                                .foregroundStyle(color(quiz.answers[index]))
                            Text(legend?.fill(row.text) ?? row.text)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Text(
                            "\(Self.topicName(row.topic)) · \(row.type) · \(row.confidence) confidence. Why: \(legend?.fill(row.why) ?? row.why)"
                        )
                        .font(.caption).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.leading, 72)
                    }
                }
            }
            .textSelection(.enabled)
            .padding(28)
            .frame(maxWidth: 860, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
    }

    private func table(_ title: String, _ rows: [(String, [CloudQuiz.Answer: Int])]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.headline)
            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 4) {
                GridRow {
                    Text("")
                    Text("True").foregroundStyle(.secondary)
                    Text("False").foregroundStyle(.secondary)
                    Text("Not sure").foregroundStyle(.secondary)
                }
                .font(.caption)
                ForEach(rows, id: \.0) { name, counts in
                    GridRow {
                        Text(Self.topicName(name))
                        Text("\(counts[.yes, default: 0])").monospacedDigit()
                        Text("\(counts[.no, default: 0])").monospacedDigit()
                        Text("\(counts[.unsure, default: 0])").monospacedDigit()
                    }
                }
            }
        }
    }

    static func topicName(_ topic: String) -> String {
        switch topic {
        case "work_study": "Work and study"
        case "identity_money": "Identity and money"
        case "": "Other"
        default: topic.prefix(1).uppercased() + topic.dropFirst()
        }
    }

    private func mark(_ answer: CloudQuiz.Answer?) -> String {
        switch answer {
        case .yes: "True"
        case .no: "False"
        case .unsure: "Not sure"
        case nil: "—"
        }
    }
    private func color(_ answer: CloudQuiz.Answer?) -> Color {
        switch answer {
        case .yes: .green
        case .no: .red
        default: .secondary
        }
    }
}
