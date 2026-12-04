import SwiftUI

struct ProfileMapView: View, Equatable {
    let places: [MapPlace]
    var selectedPlace: String? = nil
    let selectPlace: (String) -> Void
    @State private var zoom = 1.0
    @State private var focus: [Double]?
    @State private var pan = CGSize.zero
    @State private var drag = CGSize.zero
    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.places == rhs.places && lhs.selectedPlace == rhs.selectedPlace
    }
    private static let outlines: [[[Double]]] = {
        guard let url = Bundle.main.url(forResource: "world-land", withExtension: "json"),
            let data = try? Data(contentsOf: url)
        else { return [] }
        return (try? JSONDecoder().decode([[[Double]]].self, from: data)) ?? []
    }()
    static func markerColor(_ category: String) -> Color {
        switch category {
        case "Home": .teal
        case "Work": .indigo
        case "Study": .purple
        case "Travel": .orange
        case "Base": .blue
        case "Social": .pink
        default: .gray
        }
    }
    private struct Marker: Identifiable {
        let place: MapPlace
        let count: Int
        var id: String { place.id }
    }
    private func markers(at point: ([Double]) -> CGPoint) -> [Marker] {
        var groups: [String: [MapPlace]] = [:]
        var order: [String] = []
        for place in places {
            let coordinate = point(place.anchor)
            let cell = "\(Int((coordinate.x / 34).rounded())),\(Int((coordinate.y / 34).rounded()))"
            if groups[cell] == nil { order.append(cell) }
            groups[cell, default: []].append(place)
        }
        return order.reversed().compactMap { id in
            guard let group = groups[id], let first = group.first else { return nil }
            return Marker(
                place: group.first { $0.id == selectedPlace } ?? first, count: group.count)
        }
    }
    private func focusOn(_ place: MapPlace, increaseZoom: Bool = false) {
        focus = place.anchor
        zoom = increaseZoom && place.radiusMetres == nil ? min(32, max(3, zoom * 1.8)) : 1
        pan = .zero
        drag = .zero
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Spacer()
                Button {
                    zoom = max(1, zoom / 1.5)
                } label: {
                    Image(systemName: "minus.magnifyingglass")
                }.disabled(zoom <= 1).help("Zoom out")
                Button {
                    zoom = min(32, zoom * 1.5)
                } label: {
                    Image(systemName: "plus.magnifyingglass")
                }.disabled(zoom >= 32).help("Zoom in")
                if let selectedPlace, let place = places.first(where: { $0.id == selectedPlace }) {
                    Button {
                        focusOn(place, increaseZoom: true)
                    } label: {
                        Image(systemName: "scope")
                    }
                    .help("Zoom to the selected place")
                }
                Button("Fit places") {
                    focus = nil
                    zoom = 1
                    pan = .zero
                    drag = .zero
                }
            }
            if places.isEmpty {
                Text("More dated, geotagged photos are needed to show place patterns.")
                    .foregroundStyle(.secondary).padding(.vertical, 32)
            } else {
                GeometryReader { g in
                    let bounds = MapBounds.fit(focus.map { [$0] } ?? places.map(\.anchor))
                    let nearbyRadius = focus.flatMap { anchor in
                        places.first(where: { $0.anchor == anchor && $0.radiusMetres != nil })?
                            .radiusMetres
                    }
                    let scale =
                        nearbyRadius.map {
                            min(g.size.width, g.size.height) * 111_195 / ($0 * 6) * zoom
                        } ?? min(
                            g.size.width / bounds.longitudeSpan, g.size.height / bounds.latitudeSpan
                        ) * zoom
                    let point: ([Double]) -> CGPoint = { coordinate in
                        CGPoint(
                            x: g.size.width / 2 + bounds.longitudeOffset(coordinate[1]) * scale
                                + pan.width + drag.width,
                            y: g.size.height / 2 - (coordinate[0] - bounds.latitude) * scale
                                + pan.height + drag.height)
                    }
                    ZStack {
                        Canvas { context, _ in
                            for outline in Self.outlines {
                                var path = Path()
                                var last: CGPoint?
                                for coordinate in outline where coordinate.count >= 2 {
                                    let p = point([coordinate[1], coordinate[0]])
                                    if last == nil || abs(p.x - last!.x) > 180 * scale {
                                        path.move(to: p)
                                    } else {
                                        path.addLine(to: p)
                                    }
                                    last = p
                                }
                                context.stroke(
                                    path, with: .color(.secondary.opacity(0.35)), lineWidth: 0.8)
                            }
                        }.contentShape(Rectangle()).gesture(
                            DragGesture(minimumDistance: 3).onChanged { drag = $0.translation }
                                .onEnded {
                                    pan.width += $0.translation.width
                                    pan.height += $0.translation.height
                                    drag = .zero
                                })
                        if let selectedPlace,
                            let site = places.first(where: { $0.id == selectedPlace }),
                            let radius = site.radiusMetres, radius > 0
                        {
                            let height = 2 * radius * scale / 111_195
                            let latitudeScale = max(0.05, cos(site.anchor[0] * .pi / 180))
                            if height >= 4 {
                                Ellipse()
                                    .fill(Color.accentColor.opacity(0.12))
                                    .overlay {
                                        Ellipse().strokeBorder(
                                            Color.accentColor.opacity(0.8), lineWidth: 1.5)
                                    }
                                    .frame(width: height / latitudeScale, height: height)
                                    .position(point(site.anchor))
                                    .allowsHitTesting(false)
                                    .accessibilityHidden(true)
                            }
                        }
                        ForEach(markers(at: point)) { marker in
                            let place = marker.place
                            Button {
                                if marker.count > 1 { focusOn(place, increaseZoom: true) }
                                selectPlace(place.id)
                            } label: {
                                VStack(spacing: 3) {
                                    if marker.count > 1 {
                                        Text("\(marker.count)")
                                            .font(.caption.weight(.semibold)).monospacedDigit()
                                            .frame(width: 28, height: 28)
                                            .foregroundStyle(.white)
                                            .background(Color.indigo, in: Circle())
                                            .overlay {
                                                Circle().strokeBorder(.white, lineWidth: 1.5)
                                            }
                                    } else {
                                        Image(
                                            systemName: place.category == "Travel"
                                                ? "arrow.up.right.circle.fill"
                                                : "record.circle.fill"
                                        )
                                        .font(.system(size: 25))
                                        .foregroundStyle(Self.markerColor(place.category))
                                        .background(.background, in: Circle())
                                        .overlay {
                                            if selectedPlace == place.id {
                                                Circle().strokeBorder(.primary, lineWidth: 2)
                                                    .padding(-3)
                                            }
                                        }
                                        if places.count <= 10 || focus != nil || zoom >= 3
                                            || selectedPlace == place.id
                                        {
                                            Text(place.category).font(.caption2.weight(.semibold))
                                                .padding(.horizontal, 4).background(
                                                    .background.opacity(0.9), in: Capsule())
                                        }
                                    }
                                }
                            }.buttonStyle(.plain).position(point(place.anchor))
                                .help(
                                    marker.count > 1
                                        ? "\(marker.count) nearby places. Select to zoom."
                                        : "\(place.title) · \(place.label)"
                                )
                                .accessibilityLabel(
                                    marker.count > 1
                                        ? "\(marker.count) nearby places"
                                        : "\(place.title), \(place.label)")
                        }
                    }.clipped()
                }.frame(height: 370).background(
                    .quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 14)
                ).clipShape(RoundedRectangle(cornerRadius: 14))
            }
        }
    }
}
