import Foundation

// Step 3: the three checks on Gemini's replies catch planted problems. Made-up text only.

let pack = """
    # Evidence pack about Corvane Vantoskey

    ## People

    - Maelis Quorndon: named; light web research
    - P-03: possibly under 18; no web research
    - P-04: not named; no web research

    ## Part 3. Places

    ### S001 · Place
    - Where: Rua Nova, Cedofeita, near Porto
    - Clues from photos taken here:
      - sign: CAFÉ AZUL desde 1951
    ### S002 · Trip stop
    - Where: exact place kept on the Mac; near Lyon
    - Clues from photos taken here:
      - receipt: Boulangerie Rive, 2 croissants
    ### S003 · Place
    - Where: exact place kept on the Mac; near Porto

    Card CARD-01, finding F-02.

    ## Part 5. Other text from photos (not used by a finding or shown under a place)

    - 2023-04-02 · S003 · caption and text in photo: Dinner at Tasca Lume | Rua Escura 4
    - 2023-04-01 · S003 · text on a screenshot: Bar Lua menu
    - 2022-01-09 · S002 · caption: Bar Lua menu
    """

/// P-03 is a possible child named Zebulon Quorndon; the owner and P-04 are not children.
let legend = CloudLegend(
    values: [:],
    people: [
        .init(label: "Corvane Vantoskey", name: "Corvane Vantoskey", owner: true, possibleChild: false),
        .init(label: "P-03", name: "Zebulon Quorndon", owner: false, possibleChild: true),
        .init(label: "P-04", name: nil, owner: false, possibleChild: false),
    ],
    unclear: "P-00", spots: [])

func statement(_ text: String, topic: String = "habit", people: [String] = [])
    -> CloudChecks.Statement
{
    .init(text: text, topic: topic, type: "direct", confidence: "high", people: people, why: "x")
}

@main struct CheckCloudChecks {
    static func main() async throws {
        labels()
        clues()
        statements()
        hiddenNames()
        print("cloud checks: all checks passed")
    }

    static func labels() {
        let reply =
            "You met P-03 and P03 twice; your P60 form; BANK-09 and CARD-01; spot S001; P 4."
        let (invented, altered) = CloudChecks.labelProblems(reply: reply, pack: pack)
        precondition(invented == ["BANK-09"], "\(invented)")
        precondition(altered == ["P 4", "P03"], "\(altered)")
        precondition(CloudChecks.labelProblems(reply: "P-03, S002, F-02", pack: pack) == ([], []))
        // Past 99 and 999 they are still labels; ID numbers, phones and emails are sent as
        // written, so ID-01 is no label.
        precondition(
            CloudChecks.labels(in: "P-100, S1000, CARD-120, ID-01, PHONE-01, EMAIL-02")
                == ["P-100", "S1000", "CARD-120"])
    }

    static func clues() {
        let report = """
            # Places
            Some prose about S001.

            # Spot names
            S001 | confirmed | Café Azul | none | "café azul desde 1951"
            - S002 | confirmed | Boulangerie Rive | none | Boulangerie Rive
            S003 | confirmed | Café Azul | none | CAFÉ AZUL
            **S004** | confirmed | Torre | none | none
            S005 | confirmed | Bar Lua | none | Bar Lua menu
            S006 | likely | Café Sol | Café Azul | none
            | S007 | confirmed | Bar Lua | none | Bar Lua menu |
            1. S008 | confirmed | Bar Lua | none | Bar Lua menu
            S009 | known | Tasca Lume | none | Tasca Lume
            S003 | Known | Bar Lua | none | Bar Lua menu
            S010 | unknown | none | none | none
            S011 | confirmed | Torre | none | a sign seen nowhere
            """
        let answers = CloudChecks.spotAnswers(report)
        precondition(answers.count == 11 && answers["S006"]?.runnerUp == "Café Azul")
        precondition(answers["S007"]?.clue == "Bar Lua menu", "A table row")
        precondition(answers["S008"]?.status == "confirmed", "A numbered line")
        // The window finds the spot in each block the same way.
        for block in DossierText.blocks(report) where block.text.contains("Bar Lua menu") {
            precondition(CloudChecks.spotLine(block.text) != nil, "\(block)")
        }
        let problems = CloudChecks.clueProblems(report: report, pack: pack)
        // S003's last line wins: "known" is checked like "confirmed", and screen text is
        // not one of its clues. S009 quotes another spot's photo text.
        precondition(
            problems == [
                .fromAnotherSpot("S003"), .noClue("S004"), .fromAnotherSpot("S005"),
                .fromAnotherSpot("S007"), .fromAnotherSpot("S008"), .fromAnotherSpot("S009"),
                .notInPack("S011"),
            ],
            "\(problems)")
        // A spot's own photo text in Part 5 is one of its clues.
        let own = "S003 | confirmed | Tasca Lume | none | dinner at tasca lume"
        precondition(CloudChecks.clueProblems(report: own, pack: pack).isEmpty)
        precondition(
            CloudChecks.section(of: "S002", in: pack).contains("Bar Lua menu")
                && !CloudChecks.section(of: "S003", in: pack).contains("Bar Lua menu"))
    }

    static func statements() {
        let good = (1...100).map { statement("Fact number\($0) about topic\($0) and thing\($0)") }
        precondition(
            CloudChecks.statementProblems(good, pack: pack, ownerNames: []).isEmpty)
        var rows = Array(good.prefix(99))
        rows[0] = statement("You probably prefer tea to coffee every single morning")
        rows[1] = statement("You visited Lyon on 14 March 2019 for the first time")
        rows[2] = statement("You were born on 3 May 1990 in a hospital in Porto")
        rows[3] = statement("Fact number5 about topic5 and thing5")
        rows[5] = statement("You may hold a card CARD-09 that expires soon now")
        rows[6] = statement("You are religious and attend services weekly", topic: "sensitive")
        for i in 10..<23 {
            rows[i] = statement("Trip number\(i) to place\(i) in year\(i)", topic: "travel")
        }
        for i in 30..<34 {
            rows[i] = statement(
                "Maelis Quorndon and you shared fact\(i) and more\(i)", people: ["Maelis Quorndon"])
        }
        for i in 40..<44 { rows[i] = statement("P-03 joined you for event\(i) in town\(i)") }
        for i in 50..<55 {
            rows[i] = statement(
                "You and Corvane did item\(i) with stuff\(i)", people: ["Corvane Vantoskey", "you"])
        }
        let problems = CloudChecks.statementProblems(
            rows, pack: pack, ownerNames: ["Corvane Vantoskey"])
        for expected in [
            "99 statements, fewer than 100", "1: hedged", "2: exact day", "5: repeats 4",
            "6: unknown label [\"CARD-09\"]", "13 travel statements, at most 12",
            "4 statements about one person, at most 3",
        ] {
            precondition(problems.contains(expected), "Missed \(expected) in \(problems)")
        }
        precondition(!problems.contains("3: exact day"), "A birthday is allowed a day")
        precondition(!problems.contains { $0.hasPrefix("7:") }, "Sensitive guesses are allowed")
        // Counts before words that start like months, and "appears", are no dates or hedges.
        var plain = Array(good)
        plain[0] = statement("You ran 3 marathons over 2 decades in 4 markets of the city")
        plain[1] = statement("P-03 appears in more of your photos than anyone else does")
        plain[2] = statement("You took 3 separate trips and read 2 novels on each of them")
        let fine = CloudChecks.statementProblems(
            plain, pack: pack, ownerNames: [])
        precondition(fine.isEmpty, "Wrongly flagged: \(fine)")
        plain[0] = statement("You flew home on 3 Mar 2021 after a long work trip abroad")
        plain[1] = statement("You moved on September 14 to a flat near the river there")
        let dated = CloudChecks.statementProblems(
            plain, pack: pack, ownerNames: [])
        precondition(dated == ["1: exact day", "2: exact day"], "\(dated)")
        let drop = CloudChecks.statementsToDrop(
            rows, pack: pack, ownerNames: ["Corvane Vantoskey"])
        for own in [0, 1, 4, 5] { precondition(drop[own] != nil, "Kept \(own + 1)") }
        precondition(drop[0] == "hedged" && drop[4] == "repeats 4", "\(drop)")
        precondition(drop[2] == nil && drop[3] == nil && drop[6] == nil, "Dropped: \(drop)")
        precondition(drop[22] != nil && drop[21] == nil, "The 13th travel one goes")
        let left = rows.indices.filter { drop[$0] == nil }.map { rows[$0] }
        let after = CloudChecks.statementProblems(
            left, pack: pack, ownerNames: ["Corvane Vantoskey"])
        precondition(after == ["\(left.count) statements, fewer than 100"], "Still: \(after)")
        precondition(
            problems.filter { $0.hasSuffix("at most 3") }.count == 2,
            "One named person and one label, not the owner: \(problems)")
    }

    /// Only possible children's names, from the legend: a family name that was also sent
    /// with an adult's name is marked, and the owner and people sent unnamed are no hits.
    static func hiddenNames() {
        let text = """
            A summary about Corvane Vantoskey.
            You met Zebulon there, and zebulon's sister; Zebulonia is a town.
            Nothing.
            The Quorndon family moved.
            ZÉBULON wrote back.
            """
        let hits = CloudChecks.hiddenNames(in: text, legend: legend, sent: pack)
        precondition(
            hits == [
                .init(line: 2, who: "P-03", word: "Zebulon", alsoNamed: false),
                .init(line: 4, who: "P-03", word: "Quorndon", alsoNamed: true),
                .init(line: 5, who: "P-03", word: "ZÉBULON", alsoNamed: false),
            ], "\(hits)")
        let none = CloudLegend(
            values: [:], people: legend.people.filter { !$0.possibleChild }, unclear: "P-00",
            spots: [])
        precondition(CloudChecks.hiddenNames(in: text, legend: none, sent: pack).isEmpty)
    }
}
