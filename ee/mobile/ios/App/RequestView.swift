import MapKit
import SwiftUI

/// A sign-in request: who, where, and the answer controls for the stage's matching mode.
struct RequestView: View {
    @EnvironmentObject var model: Model
    @Environment(\.dismiss) private var dismiss
    let pending: Pending
    @State private var typed = ""
    @FocusState private var typing: Bool

    var body: some View {
        let c = pending.challenge
        ScrollView {
            VStack(spacing: 14) {
                TimelineView(.periodic(from: .now, by: 1)) { ctx in
                    let left = max(0, pending.expires.timeIntervalSince(ctx.date))
                    let total = max(1, pending.expires.timeIntervalSince(pending.opened))
                    VStack(spacing: 6) {
                        OrgIcon(account: pending.account, size: 72)
                            .padding(16)
                            .overlay {
                                Circle().stroke(Color(.systemGray5), lineWidth: 5)
                                Circle().trim(from: 0, to: left / total)
                                    .stroke(
                                        Color.brand,
                                        style: StrokeStyle(lineWidth: 5, lineCap: .round)
                                    )
                                    .rotationEffect(.degrees(-90))
                                    .animation(.linear(duration: 1), value: left)
                            }
                            .accessibilityElement()
                            .accessibilityLabel("\(Int(left)) seconds left")
                        Text(c.title).font(.title.bold()).multilineTextAlignment(.center).padding(
                            .top, 8)
                        Text(
                            [
                                pending.account.name,
                                pending.account.username,
                                "\(Duration.seconds(left).formatted(.time(pattern: .minuteSecond))) left",
                            ].compactMap { $0 }.joined(separator: " · ")
                        )
                        .font(.subheadline).foregroundStyle(.secondary).monospacedDigit()
                    }
                }

                if let geo = c.geo { LocationMap(geo: geo, label: pending.location) }

                VStack(spacing: 0) {
                    let rows =
                        c.extra.filter { $0.key != "Application" }.sorted { $0.key < $1.key }
                        + (c.clientIp.map { [("IP Address", $0)] } ?? [])
                    ForEach(Array(rows.enumerated()), id: \.offset) { i, row in
                        LabeledContent(row.0, value: row.1).padding(.vertical, 11)
                        if i < rows.count - 1 { Divider() }
                    }
                }
                .padding(.horizontal, 16)
                .background(
                    Color(.secondarySystemGroupedBackground),
                    in: RoundedRectangle(cornerRadius: 26, style: .continuous))

                if let error = model.sheetError {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .font(.footnote).foregroundStyle(.red)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                answers(c)

                Label {
                    Text("Secured by authentik")
                } icon: {
                    Image("Icon").resizable().frame(width: 16, height: 16)
                }
                .font(.footnote).foregroundStyle(.secondary).padding(.top, 4)
            }
            .padding(16)
        }
        .background(Color(.systemGroupedBackground))
        .overlay(alignment: .topTrailing) {
            Button("Close", systemImage: "xmark") { dismiss() }
                .labelStyle(.iconOnly).buttonStyle(.bordered).buttonBorderShape(.circle).tint(
                    .secondary
                )
                .padding(16)
        }
        .task(id: c.txId) {
            try? await Task.sleep(for: .seconds(pending.expires.timeIntervalSinceNow))
            if !Task.isCancelled { model.sheet = .expired }
        }
    }

    @ViewBuilder private func answers(_ c: Challenge) -> some View {
        if !c.numberChoices.isEmpty {
            Text("Tap the number shown on your sign-in screen.")
                .font(.footnote).foregroundStyle(.secondary).frame(
                    maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 10) {
                ForEach(c.numberChoices, id: \.self) { n in
                    Button {
                        model.decide(pending, .accept, number: n)
                    } label: {
                        Text("\(n)").font(.largeTitle.weight(.semibold)).monospacedDigit()
                            .frame(maxWidth: .infinity, minHeight: 64)
                    }
                    .background(
                        Color(.secondarySystemGroupedBackground),
                        in: RoundedRectangle(cornerRadius: 26, style: .continuous))
                }
            }
            no
        } else if c.numberInput {
            Text("Enter the number shown on your sign-in screen.")
                .font(.footnote).foregroundStyle(.secondary).frame(
                    maxWidth: .infinity, alignment: .leading)
            TextField("00", text: $typed)
                .keyboardType(.numberPad)
                .focused($typing)
                .font(.system(size: 40, weight: .semibold).monospacedDigit())
                .multilineTextAlignment(.center)
                .frame(width: 150, height: 72)
                .background(
                    Color(.secondarySystemGroupedBackground),
                    in: RoundedRectangle(cornerRadius: 20, style: .continuous)
                )
                .onAppear { typing = true }
                // Numbers are always two digits: submit on the second one.
                .onChange(of: typed) {
                    typed = String(typed.filter(\.isNumber).prefix(2))
                    if typed.count == 2, let n = UInt32(typed) {
                        model.decide(pending, .accept, number: n)
                    }
                }
            no
        } else {
            Button {
                model.decide(pending, .accept)
            } label: {
                Label("Yes, It's Me", systemImage: "faceid").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent).controlSize(.large).buttonBorderShape(.capsule)
            no
        }
    }

    private var no: some View {
        Button {
            model.sheet = .report(pending)
        } label: {
            Text("No, It's Not Me").frame(maxWidth: .infinity)
        }
        .buttonStyle(.bordered).controlSize(.large).buttonBorderShape(.capsule).tint(.primary)
    }
}

/// Approximate location of the sign-in, from the instance's GeoIP lookup.
private struct LocationMap: View {
    let geo: Geo
    let label: String

    var body: some View {
        let center = CLLocationCoordinate2D(latitude: geo.lat, longitude: geo.long)
        Map(
            initialPosition: .region(
                MKCoordinateRegion(
                    center: center, latitudinalMeters: 80000, longitudinalMeters: 80000)),
            interactionModes: []
        ) {
            MapCircle(center: center, radius: 15000)
                .foregroundStyle(Color.brand.opacity(0.15))
                .stroke(Color.brand.opacity(0.5), lineWidth: 1)
            Annotation(label, coordinate: center) {
                Circle().fill(Color.brand).frame(width: 16, height: 16).overlay(
                    Circle().stroke(.white, lineWidth: 3))
            }
            .annotationTitles(.hidden)
        }
        .frame(height: 156)
        .clipShape(RoundedRectangle(cornerRadius: 26, style: .continuous))
        .overlay(alignment: .bottomLeading) {
            Label("\(label) · approximate", systemImage: "mappin")
                .font(.footnote.weight(.semibold))
                .padding(.horizontal, 12).padding(.vertical, 6)
                .background(.regularMaterial, in: Capsule())
                .padding(10)
        }
        .accessibilityElement()
        .accessibilityLabel("Map of the approximate sign-in location, \(label)")
    }
}

/// After "No, it's not me". Either answer denies; reporting also flags it for the admins.
struct ReportView: View {
    @EnvironmentObject var model: Model
    let pending: Pending

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: "exclamationmark.shield.fill")
                .font(.system(size: 36)).foregroundStyle(.red)
                .frame(width: 72, height: 72).background(Color.red.opacity(0.12), in: Circle())
            Text("Sign-in Blocked").font(.title.bold()).padding(.top, 8)
            Text(
                "Nobody got into \(pending.app). If you didn't try to sign in, someone may know your password."
            )
            .multilineTextAlignment(.center).foregroundStyle(.secondary)
            Spacer()
            if let error = model.sheetError {
                Label(error, systemImage: "exclamationmark.triangle.fill")
                    .font(.footnote).foregroundStyle(.red)
            }
            Button {
                model.decide(pending, .report)
            } label: {
                Text("Report to \(pending.account.name)").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent).controlSize(.large).buttonBorderShape(.capsule).tint(
                .red)
            Button {
                model.decide(pending, .deny)
            } label: {
                Text("It Was Me, Just Cancel").frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered).controlSize(.large).buttonBorderShape(.capsule).tint(.primary)
            Text("Reporting tells your administrators and is logged as suspicious activity.")
                .font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }
        .padding(24)
    }
}

struct ExpiredView: View {
    var body: some View {
        ResultView(
            symbol: "clock.badge.xmark", color: .secondary, title: "Request Expired",
            detail: "Start signing in again to get a new request.", button: "OK"
        )
    }
}

private struct ResultView: View {
    @EnvironmentObject var model: Model
    let symbol: String
    let color: Color
    let title: String
    let detail: String
    let button: String

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: symbol).font(.system(size: 72)).foregroundStyle(color).padding(
                .top, 24)
            Text(title).font(.title.bold()).padding(.top, 12)
            Text(detail).multilineTextAlignment(.center).foregroundStyle(.secondary)
            Spacer()
            Button {
                model.sheet = nil
            } label: {
                Text(button).frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered).controlSize(.large).buttonBorderShape(.capsule).tint(.primary)
        }
        .padding(24)
    }
}
