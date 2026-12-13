#if os(iOS)
    import AuthenticationServices
    import OSLog
    import UIKit
    import WebKit

    /// iOS Enterprise SSO (Redirect) extension: renders flows with an endpoint stage in a web view,
    /// proving the device with tokens signed by ak-platform-endpoint (see `EndpointFlowSession`).
    final class AuthenticationViewController: UIViewController, WKNavigationDelegate,
        ASAuthorizationProviderExtensionAuthorizationRequestHandler
    {
        private let logger = Logger(
            subsystem: Bundle.main.bundleIdentifier!, category: "AuthenticationViewController")
        private let webView = WKWebView()
        private var session: EndpointFlowSession?
        // ponytail: flows cached per extension process for 5 minutes.
        private static var flowsCache: (flows: [String], fetched: Date)?

        override func loadView() {
            self.webView.navigationDelegate = self
            // authentik orange, as in the app's AccentColor.
            let brand = UIColor(red: 0.992, green: 0.294, blue: 0.176, alpha: 1)

            let logo = UIImageView(image: UIImage(named: "brand_white"))
            logo.contentMode = .scaleAspectFit
            logo.translatesAutoresizingMaskIntoConstraints = false
            // The SVG's intrinsic size is huge; pin it to 28pt high at its aspect ratio.
            NSLayoutConstraint.activate([
                logo.heightAnchor.constraint(equalToConstant: 28),
                logo.widthAnchor.constraint(
                    equalTo: logo.heightAnchor, multiplier: 3767.3 / 592.89),
            ])
            logo.isAccessibilityElement = true
            logo.accessibilityLabel = "authentik"
            let cancel = UIButton(
                configuration: .plain(),
                primaryAction: UIAction(title: "Cancel") { [weak self] _ in
                    self?.session?.cancel()
                })
            cancel.tintColor = .white
            cancel.setContentHuggingPriority(.required, for: .horizontal)
            let header = UIStackView(arrangedSubviews: [logo, UIView(), cancel])
            header.alignment = .center
            header.isLayoutMarginsRelativeArrangement = true
            header.directionalLayoutMargins = .init(top: 16, leading: 16, bottom: 16, trailing: 16)
            header.backgroundColor = brand
            let stack = UIStackView(arrangedSubviews: [header, self.webView])
            stack.axis = .vertical
            stack.translatesAutoresizingMaskIntoConstraints = false

            // Orange behind the status bar / sheet grabber too.
            let root = UIView()
            root.backgroundColor = brand
            root.addSubview(stack)
            NSLayoutConstraint.activate([
                stack.topAnchor.constraint(equalTo: root.safeAreaLayoutGuide.topAnchor),
                stack.bottomAnchor.constraint(equalTo: root.bottomAnchor),
                stack.leadingAnchor.constraint(equalTo: root.leadingAnchor),
                stack.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            ])
            self.view = root
        }

        func beginAuthorization(with request: ASAuthorizationProviderExtensionAuthorizationRequest)
        {
            Task { @MainActor in await self.begin(request) }
        }

        private func begin(_ request: ASAuthorizationProviderExtensionAuthorizationRequest) async {
            guard let creds = DeviceCredentials.load() else {
                self.logger.debug("SSOE: device not enrolled")
                request.doNotHandle()
                return
            }
            let flows: [String]
            do {
                flows = try await Self.flows(creds)
            } catch {
                self.logger.error("SSOE: failed to fetch endpoint flows: \(error)")
                request.doNotHandle()
                return
            }
            guard
                isEndpointFlow(
                    url: request.url.absoluteString, authentikUrl: creds.authentikURL, flows: flows)
            else {
                request.doNotHandle()
                return
            }
            let session = EndpointFlowSession(request: request) {
                try signEndpointToken(
                    deviceToken: creds.deviceToken, deviceIdentifier: creds.deviceIdentifier)
            }
            self.session = session
            request.presentAuthorizationViewController { _, error in
                Task { @MainActor in
                    if let error {
                        self.logger.error("SSOE: failed to present: \(error)")
                        session.cancel()
                        return
                    }
                    await session.start(in: self.webView)
                }
            }
        }

        private static func flows(_ creds: DeviceCredentials) async throws -> [String] {
            if let cache = Self.flowsCache, cache.fetched.timeIntervalSinceNow > -300 {
                return cache.flows
            }
            let flows = try await endpointFlows(
                authentikUrl: creds.authentikURL, deviceToken: creds.deviceToken)
            Self.flowsCache = (flows, Date())
            return flows
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction)
            async
            -> WKNavigationActionPolicy
        {
            guard let session = self.session else { return .allow }
            return await session.decide(webView, navigationAction)
        }
    }
#endif
