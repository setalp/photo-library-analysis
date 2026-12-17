import Foundation

/// Checks on what Gemini sent back: possible children's names, quoted place clues, labels,
/// and the statement rules. Each returns problems for the app to show or to ask about again.
enum CloudChecks {
    // MARK: Labels

    /// The engine's labels: possible children and people sent unnamed (P-07), bank and card
    /// numbers, findings, and spots. Numbers run past 99 and 999 when there are more.
    static let label = try! NSRegularExpression(
        pattern: #"\b(?:P-\d{2,}|(?:BANK|CARD|F)-\d{2,}|S\d{3,})\b"#)
    private static let looseLabel = try! NSRegularExpression(pattern: #"\b[Pp] ?-? ?\d{1,4}\b"#)

    static func labels(in text: String) -> Set<String> {
        Set(matches(label, text))
    }

    /// Labels the pack never had, and sent people labels written another way ("P03", "P 3").
    /// Other codes such as the UK tax form "P60" are not labels unless P-60 was sent.
    static func labelProblems(reply: String, pack: String) -> (
        invented: [String], altered: [String]
    ) {
        let sent = labels(in: pack)
        let seen = labels(in: reply)
        let numbers = Set(sent.filter { $0.hasPrefix("P-") }.compactMap { Int($0.dropFirst(2)) })
        let altered = Set(matches(looseLabel, reply)).subtracting(seen).filter {
            Int($0.filter(\.isNumber)).map(numbers.contains) ?? false
        }
        return (seen.subtracting(sent).sorted(), altered.sorted())
    }

    // MARK: Places

    struct SpotAnswer: Equatable {
        var status: String
        var name: String
        var runnerUp: String
        var clue: String
    }
    enum ClueProblem: Equatable {
        /// Called confirmed with no quoted clue.
        case noClue(String)
        /// The quoted clue is nowhere in the pack.
        case notInPack(String)
        /// The quoted clue belongs to another spot, such as a receipt from elsewhere.
        case fromAnotherSpot(String)
    }

    /// The dossier's "Spot names" lines: `S000 | status | name | runner-up | clue`.
    static func spotAnswers(_ report: String) -> [String: SpotAnswer] {
        var answers: [String: SpotAnswer] = [:]
        for line in report.split(separator: "\n", omittingEmptySubsequences: false) {
            guard let (spot, fields) = spotLine(String(line)) else { continue }
            let rest = fields + Array(repeating: "", count: 4)
            answers[spot] = SpotAnswer(
                status: rest[0], name: rest[1], runnerUp: rest[2], clue: rest[3])
        }
        return answers
    }

    /// The spot a "Spot names" line is about and the fields after it, however Gemini wrote
    /// the line: plain, as a bullet, numbered, or as a table row.
    static func spotLine(_ line: String) -> (spot: String, fields: [String])? {
        var text = line.trimmingCharacters(in: CharacterSet(charactersIn: " \t*-+•`>"))
        if let number = text.range(of: #"^\d{1,3}[.)]\s+"#, options: .regularExpression) {
            text.removeSubrange(number)
        }
        text = text.trimmingCharacters(in: CharacterSet(charactersIn: " |"))
        let parts = text.split(separator: "|", omittingEmptySubsequences: false).map {
            $0.trimmingCharacters(in: CharacterSet(charactersIn: " *`"))
        }
        guard parts.count >= 3, parts[0].count >= 4, parts[0].first == "S",
            parts[0].dropFirst().allSatisfy(\.isNumber)
        else { return nil }
        return (parts[0], Array(parts.dropFirst()))
    }

    /// A place may be called confirmed (or known) only by quoting words from that spot's own
    /// clues.
    static func clueProblems(report: String, pack: String) -> [ClueProblem] {
        let whole = plain(pack)
        return spotAnswers(report).sorted { $0.key < $1.key }.compactMap { spot, answer in
            let status = answer.status.lowercased()
            guard status.hasPrefix("confirm") || status.hasPrefix("known") else { return nil }
            let clue = plain(answer.clue)
            if clue.isEmpty || clue == "none" { return .noClue(spot) }
            if plain(section(of: spot, in: pack)).contains(clue) { return nil }
            return whole.contains(clue) ? .fromAnotherSpot(spot) : .notInPack(spot)
        }
    }

    /// A spot's own lines in the pack: its Part 3 block, from its heading to the next
    /// heading, and the Part 5 photo text tagged with it ("- 2021-05-03 · S001 · caption:
    /// …"), except text on a screen, which says nothing about where a photo was taken.
    static func section(of spot: String, in pack: String) -> String {
        var own: [Substring] = []
        if let start = pack.range(of: "### \(spot) ·") {
            let rest = pack[start.upperBound...]
            own.append(rest[..<(rest.range(of: "\n#")?.lowerBound ?? rest.endIndex)])
        }
        if let part = pack.range(of: "\n## Part 5.") {
            let rest = pack[part.upperBound...]
            let lines = rest[..<(rest.range(of: "\n## ")?.lowerBound ?? rest.endIndex)]
            for line in lines.split(separator: "\n") where line.hasPrefix("- ") {
                guard let tag = line.range(of: " · \(spot) · "),
                    let colon = line[tag.upperBound...].range(of: ": "),
                    !line[tag.upperBound..<colon.lowerBound].contains("screen")
                else { continue }
                own.append(line[colon.upperBound...])
            }
        }
        return own.joined(separator: "\n")
    }

    /// Lower case, quotes dropped, spaces collapsed: a quote may differ in those.
    private static func plain(_ text: String) -> String {
        text.lowercased()
            .filter { !"\"'“”‘’«»".contains($0) }
            .split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    // MARK: Statements

    struct Statement: Codable, Equatable, Sendable {
        var text: String
        var topic: String
        var type: String
        var confidence: String
        var people: [String]
        var why: String
    }

    static let wanted = 100
    /// Asked for in the first request: a few spare, so that the ones the rules drop rarely
    /// need a second request, which costs as much as the first.
    static let asked = 110
    static let topicLimits = ["identity_money": 8, "travel": 12]
    static let perPerson = 3

    /// The rules from the plan, one line per problem: "n: reason" for a statement's own,
    /// then the count and the limits.
    static func statementProblems(_ rows: [Statement], pack: String, ownerNames: [String])
        -> [String]
    {
        // The first request asks for a few spare, so only too few is a problem.
        var problems =
            rows.count >= wanted ? [] : ["\(rows.count) statements, fewer than \(wanted)"]
        problems += ownProblems(rows, pack: pack).map {
            "\($0.index + 1): \($0.reason)"
        }
        for (topic, most) in topicLimits.sorted(by: { $0.key < $1.key }) {
            let count = rows.filter { $0.topic == topic }.count
            if count > most { problems.append("\(count) \(topic) statements, at most \(most)") }
        }
        // Each other person: by label in the text, or by the names Gemini lists.
        let owner = owner(ownerNames)
        var counts: [String: Int] = [:]
        for row in rows {
            for who in people(row, owner: owner) { counts[who, default: 0] += 1 }
        }
        problems += counts.filter { $0.value > perPerson }.map(\.value).sorted().map {
            "\($0) statements about one person, at most \(perPerson)"
        }
        return problems
    }

    /// The statements to replace or drop, by index, each with its reason: each with a
    /// problem of its own, then those past a topic's or a person's limit (the later ones).
    /// The count is not checked.
    static func statementsToDrop(_ rows: [Statement], pack: String, ownerNames: [String])
        -> [Int: String]
    {
        var drop: [Int: String] = [:]
        for problem in ownProblems(rows, pack: pack) {
            drop[problem.index] = drop[problem.index] ?? problem.reason
        }
        for (topic, most) in topicLimits.sorted(by: { $0.key < $1.key }) {
            let over = rows.indices.filter { drop[$0] == nil && rows[$0].topic == topic }
            for i in over.dropFirst(most) { drop[i] = "more than \(most) \(topic) statements" }
        }
        let owner = owner(ownerNames)
        var counts: [String: Int] = [:]
        for i in rows.indices where drop[i] == nil {
            let who = people(rows[i], owner: owner)
            if who.contains(where: { counts[$0, default: 0] >= perPerson }) {
                drop[i] = "more than \(perPerson) statements about one person"
                continue
            }
            for one in who { counts[one, default: 0] += 1 }
        }
        return drop
    }

    /// Each statement's own problems, in order: an unknown label, a hedge, an exact day, or
    /// repeating an earlier statement.
    private static func ownProblems(_ rows: [Statement], pack: String)
        -> [(index: Int, reason: String)]
    {
        var problems: [(index: Int, reason: String)] = []
        let sent = labels(in: pack)
        var seen: [Set<String>] = []
        let hedge = try! NSRegularExpression(
            pattern: #"\b(probably|perhaps|maybe|may have|might|seems?|likely)\b"#,
            options: .caseInsensitive)
        // Whole month names only: "3 marathons" and "2 decades" are not dates.
        let month =
            "(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?"
            + "|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)(?![a-z])"
        let day = try! NSRegularExpression(
            pattern: #"\b(?:\d{1,2}(?:st|nd|rd|th)? "# + month + "|" + month
                + #" \d{1,2}(?!\d)|\d{4}-\d\d-\d\d)\b"#,
            options: .caseInsensitive)
        let event = try! NSRegularExpression(
            pattern: #"\b(born|birthday|married|wedding|graduat|died|engaged)"#,
            options: .caseInsensitive)
        for (i, row) in rows.enumerated() {
            let unknown = labels(in: row.text).subtracting(sent)
            if !unknown.isEmpty { problems.append((i, "unknown label \(unknown.sorted())")) }
            if !matches(hedge, row.text).isEmpty { problems.append((i, "hedged")) }
            if !matches(day, row.text).isEmpty && matches(event, row.text).isEmpty {
                problems.append((i, "exact day"))
            }
            let mine = words(row.text)
            if let m = seen.firstIndex(where: { other in
                !mine.isEmpty
                    && Double(mine.intersection(other).count) / Double(mine.union(other).count)
                        >= 0.8
            }) {
                problems.append((i, "repeats \(m + 1)"))
            }
            seen.append(mine)
        }
        return problems
    }

    private static func owner(_ names: [String]) -> Set<String> {
        Set(names.map { $0.lowercased() } + ["you", "owner", "the owner"])
    }

    /// The other people a statement is about: labels in its text and the names Gemini lists.
    private static func people(_ row: Statement, owner: Set<String>) -> Set<String> {
        let named = row.people.map { $0.trimmingCharacters(in: .whitespaces).lowercased() }
            .filter { !$0.isEmpty && !owner.contains($0) && labels(in: $0.uppercased()).isEmpty }
        return Set(named).union(labels(in: row.text).filter { $0.hasPrefix("P-") })
    }

    /// Words of three letters or more, and labels, so the same fact about two people is
    /// not a repeat.
    private static func words(_ text: String) -> Set<String> {
        let plain = text.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init)
        return Set(plain.filter { $0.count > 2 }).union(labels(in: text))
    }

    // MARK: Children's names

    struct HiddenName: Codable, Equatable, Sendable {
        var line: Int
        /// The possible child's label, such as P-03.
        var who: String
        /// The word as written. Shown to the owner only; never logged.
        var word: String
        /// Also in what was sent, such as a family name the owner shares: Gemini had it
        /// anyway.
        var alsoNamed: Bool

        enum CodingKeys: String, CodingKey {
            case line, who, word
            case alsoNamed = "also_named"
        }
    }

    /// Possible children's names in text that came back, line by line: each word of the
    /// name the legend holds for a possible child, whole, with case and accents ignored. Only their
    /// labels were sent, so such a word came from Gemini's research unless it was also sent.
    static func hiddenNames(in text: String, legend: CloudLegend, sent: String) -> [HiddenName] {
        let children = legend.people.filter { $0.possibleChild && !$0.owner }.map {
            (label: $0.label, words: Set(nameWords($0.name ?? "").map(fold)))
        }
        guard children.contains(where: { !$0.words.isEmpty }) else { return [] }
        let sentWords = Set(nameWords(sent).map(fold))
        var hits: [HiddenName] = []
        for (index, line) in text.components(separatedBy: "\n").enumerated() {
            let written = nameWords(line)
            for child in children {
                var seen = Set<String>()
                for word in written {
                    let folded = fold(word)
                    guard child.words.contains(folded), seen.insert(folded).inserted else {
                        continue
                    }
                    hits.append(
                        HiddenName(
                            line: index + 1, who: child.label, word: String(word),
                            alsoNamed: sentWords.contains(folded)))
                }
            }
        }
        return hits
    }

    /// A word as it is compared: case and accents ignored, so "Mía" matches "MIA".
    private static func fold(_ word: Substring) -> String {
        word.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil)
    }

    /// Words as names are written: runs of letters and digits, two or more long.
    private static func nameWords(_ text: String) -> [Substring] {
        text.split { !$0.isLetter && !$0.isNumber }.filter { $0.count >= 2 }
    }

    private static func matches(_ pattern: NSRegularExpression, _ text: String) -> [String] {
        let range = NSRange(text.startIndex..., in: text)
        return pattern.matches(in: text, range: range).compactMap {
            Range($0.range, in: text).map { String(text[$0]) }
        }
    }
}
