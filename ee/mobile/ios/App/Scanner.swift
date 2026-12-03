import SwiftUI
import VisionKit

/// Camera QR scanner; calls `onScan` with the first QR payload it sees.
struct Scanner: UIViewControllerRepresentable {
    let onScan: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let vc = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            isHighlightingEnabled: true
        )
        vc.delegate = context.coordinator
        try? vc.startScanning()
        return vc
    }

    func updateUIViewController(_: DataScannerViewController, context _: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(onScan: onScan) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let onScan: (String) -> Void
        private var done = false

        init(onScan: @escaping (String) -> Void) { self.onScan = onScan }

        func dataScanner(
            _: DataScannerViewController, didAdd items: [RecognizedItem],
            allItems _: [RecognizedItem]
        ) {
            guard !done else { return }
            for case .barcode(let code) in items {
                guard let payload = code.payloadStringValue else { continue }
                done = true
                onScan(payload)
                return
            }
        }
    }
}
