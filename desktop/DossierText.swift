import Foundation
import SwiftUI

/// The dossier as Gemini wrote it, split into headings, paragraphs and lists for reading.
/// The words are never changed: labels stay, and only links Google listed as sources open.
enum DossierText {
    enum Kind: Equatable, Sendable {
        case heading(Int)
        case paragraph
        case bullet
        case numbered(String)
        case quote
        case rule
        /// A line of the "Spot names" answers, or another line with columns.
        case row
    }
    struct Block: Identifiable, Equatable, Sendable {
        var id: Int
        var kind: Kind
        var text: String
        /// The lines of the original text, counted from 1, for notes found by line.
        var lines: ClosedRange<Int>
    }

    static let labelScheme = "atlas-label"

    /// The dossier split into blocks and styled once, for reading; made again only when the
    /// text, its sources or the labels that can be explained change.
    struct Page: Equatable {
        struct Item: Identifiable, Equatable {
            var block: Block
            var text: AttributedString
            var id: Int { block.id }
        }
        var items: [Item] = []

        init() {}
        init(_ text: String, sources: Set<String>, labels: Set<String>) {
            items = DossierText.blocks(text).map {
                Item(block: $0, text: DossierText.inline($0.text, sources: sources, labels: labels))
            }
        }
    }

    static func blocks(_ text: String) -> [Block] {
        var blocks: [Block] = []
        var open: (kind: Kind, text: String, first: Int, last: Int)?
        func close() {
            if let block = open {
                blocks.append(
                    Block(
                        id: blocks.count, kind: block.kind,
                        text: block.text.trimmingCharacters(in: .whitespaces),
                        lines: block.first...block.last))
            }
            open = nil
        }
        /// A block of one line, such as a heading, a rule or a row.
        func single(_ kind: Kind, _ text: String, _ n: Int) {
            close()
            open = (kind, text, n, n)
            close()
        }
        let numbered = try! NSRegularExpression(pattern: #"^(\d{1,3})[.)]\s+"#)
        for (index, raw) in text.components(separatedBy: "\n").enumerated() {
            let n = index + 1
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty {
                close()
                continue
            }
            if let level = heading(line) {
                single(.heading(level.0), level.1, n)
            } else if line.allSatisfy({ "-*_".contains($0) }) && line.count >= 3 {
                single(.rule, "", n)
            } else if let marker = ["- ", "* ", "+ ", "• "].first(where: line.hasPrefix) {
                close()
                open = (.bullet, String(line.dropFirst(marker.count)), n, n)
            } else if let match = numbered.firstMatch(
                in: line, range: NSRange(line.startIndex..., in: line)),
                let number = Range(match.range(at: 1), in: line),
                let whole = Range(match.range, in: line)
            {
                close()
                open = (.numbered(String(line[number])), String(line[whole.upperBound...]), n, n)
            } else if line.hasPrefix(">") {
                let body = line.dropFirst().trimmingCharacters(in: .whitespaces)
                if open?.kind == .quote {
                    open!.text += " " + body
                    open!.last = n
                } else {
                    close()
                    open = (.quote, body, n, n)
                }
            } else if line.contains(" | ") || line.hasPrefix("|") {
                close()
                if line.filter({ $0 != "|" && $0 != "-" && $0 != ":" && $0 != " " }).isEmpty {
                    continue
                }
                single(.row, line, n)
            } else if var block = open {
                block.text += " " + line
                block.last = n
                open = block
            } else {
                close()
                open = (.paragraph, line, n, n)
            }
        }
        close()
        return blocks
    }

    private static func heading(_ line: String) -> (Int, String)? {
        let hashes = line.prefix { $0 == "#" }.count
        guard (1...6).contains(hashes), line.dropFirst(hashes).first == " " else {
            // "**Summary**" alone on a line reads as a heading too.
            if line.hasPrefix("**") && line.hasSuffix("**") && line.count > 4
                && !line.dropFirst(2).dropLast(2).contains("**")
            {
                return (3, String(line.dropFirst(2).dropLast(2)))
            }
            return nil
        }
        return (hashes, line.dropFirst(hashes).trimmingCharacters(in: .whitespaces))
    }

    /// Bold, italics and code as written. Links open only when Google listed them as
    /// sources and they are http or https; labels become links that explain them.
    static func inline(_ text: String, sources: Set<String>, labels: Set<String>)
        -> AttributedString
    {
        let options = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .inlineOnlyPreservingWhitespace,
            failurePolicy: .returnPartiallyParsedIfPossible)
        var out =
            (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
        for run in out.runs {
            if let link = run.link {
                let allowed =
                    CloudModel.safeLink(link.absoluteString) != nil
                    && sources.contains(link.absoluteString)
                out[run.range].link = allowed ? link : nil
                if !allowed { out[run.range].foregroundColor = nil }
            }
            if run.imageURL != nil { out[run.range].imageURL = nil }
        }
        let plain = String(out.characters)
        let range = NSRange(plain.startIndex..., in: plain)
        for match in CloudChecks.label.matches(in: plain, range: range) {
            guard let found = Range(match.range, in: plain) else { continue }
            let label = String(plain[found])
            guard labels.contains(label) else { continue }
            let start = plain.distance(from: plain.startIndex, to: found.lowerBound)
            let lower = out.characters.index(out.startIndex, offsetBy: start)
            let upper = out.characters.index(lower, offsetBy: label.count)
            // Never inside a link: a label in a link would be a filled-in link.
            guard out[lower..<upper].runs.allSatisfy({ $0.link == nil }) else { continue }
            out[lower..<upper].link = URL(string: "\(labelScheme):\(label)")
            out[lower..<upper].foregroundColor = .accentColor
        }
        return out
    }
}
