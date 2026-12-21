import Foundation

// Step 3: the checks on Gemini's replies catch planted problems. Made-up text only.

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
    - Where: near Lyon
    - Clues from photos taken here:
      - receipt: Boulangerie Rive, 2 croissants
    ### S003 · Place
    - Where: near Porto

    Card CARD-01, finding F-02.

    ## Part 5. Other text from photos (not used by a finding or shown under a place)

    - 2023-04-02 · S003 · caption and text in photo: Dinner at Tasca Lume | Rua Escura 4
    - 2023-04-01 · S003 · text on a screenshot: Bar Lua menu
    - 2022-01-09 · S002 · caption: Bar Lua menu
    """

func statement(_ text: String, topic: String = "habit", people: [String] = [])
    -> CloudChecks.Statement
{
    .init(text: text, topic: topic, type: "direct", confidence: "high", people: people, why: "x")
}

@main struct CheckCloudChecks {
    static func main() async throws {
        labels()
        statements()
        legendExplains()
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

    /// A label's meaning, for the Who's who and the quiz: people are only labels in packs
    /// made by earlier versions, whose legends still read.
    static func legendExplains() {
        let saved = Data(
            #"""
            {"version": "cloud-pack-v1", "unclear": "P-00",
             "values": {"CARD-01": {"value": "4111 1111 1111 1111", "description": "a card"}},
             "people": [
               {"label": "Corvane Vantoskey", "name": "Corvane Vantoskey", "owner": true,
                "possible_child": false},
               {"label": "P-03", "name": "Zebulon Quorndon", "owner": false, "possible_child": true},
               {"label": "P-04", "name": null, "owner": false, "possible_child": false}],
             "spots": [{"id": "S001", "kind": "place", "exact": false, "child_school": false,
                        "town": "Porto", "local": "Café Azul"}]}
            """#.utf8)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let old = try! decoder.decode(CloudLegend.self, from: saved)
        precondition(old.explain("P-03") == "Zebulon Quorndon" && old.explain("P-04") == "someone")
        precondition(old.ownerNames == ["Corvane Vantoskey", "Corvane Vantoskey"])
        precondition(old.explain("CARD-01") == "4111 1111 1111 1111 (a card)")
        precondition(old.explain("S001") == "Café Azul, near Porto")
        precondition(old.fill("CARD-01 at S001") == "4111 1111 1111 1111 at Café Azul")
        precondition(old.explain("P-00") == nil && old.explain("S009") == nil)
    }
}
