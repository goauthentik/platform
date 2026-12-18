#if os(iOS)
    import AuthenticationServices
    import OSLog
    import Sentry
    import UIKit
    import WebKit

    /// iOS Enterprise SSO (Redirect) extension: renders flows with an endpoint stage in a web view,
    /// proving the device with tokens signed by the in-process sysd (ak-sysd-core) (see `EndpointFlowSession`).
    final class AuthenticationViewController: UIViewController, WKNavigationDelegate,
        ASAuthorizationProviderExtensionAuthorizationRequestHandler
    {
        private let logger = Logger(
            subsystem: Bundle.main.bundleIdentifier!, category: "AuthenticationViewController")
        /// Made in `loadView`: AppSSO creates this controller on an XPC queue, and WebKit traps
        /// when it's first initialized off the main thread.
        private var webView: WKWebView!
        private var session: EndpointFlowSession?

        override init(nibName: String?, bundle: Bundle?) {
            super.init(nibName: nibName, bundle: bundle)
            Telemetry.setup()
        }

        required init?(coder: NSCoder) {
            super.init(coder: coder)
            Telemetry.setup()
        }

        deinit {
            SentrySDK.flush(timeout: 3)
        }

        override func loadView() {
            self.webView = WKWebView()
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
            self.logger.info("request for \(request.url.absoluteString, privacy: .public)")
            // Host and path only: queries can carry codes and tokens.
            let target = "\(request.url.host() ?? "?")\(request.url.path())"
            Log.add("SSO extension: request for \(target) from \(request.callerBundleIdentifier)")
            guard let sysd = Sysd.shared else {
                self.logger.error("failed to start sysd")
                Log.add("SSO extension: failed to start sysd")
                request.doNotHandle()
                return
            }
            do {
                guard try await sysd.isEndpointFlow(url: request.url.absoluteString) else {
                    self.logger.info("not an endpoint flow, passing through")
                    Log.add(
                        "SSO extension: \(target) isn't a flow with an endpoint stage, passing through"
                    )
                    request.doNotHandle()
                    return
                }
            } catch {
                self.logger.error(
                    "failed to check for endpoint flow: \(error, privacy: .public)")
                Log.add(
                    "SSO extension: checking \(request.url.host() ?? "request") failed: \(error)")
                request.doNotHandle()
                return
            }
            Log.add("SSO extension: signing in to \(request.url.host() ?? "authentik")")
            let session = EndpointFlowSession(request: request) {
                try await sysd.signEndpointToken(url: request.url.absoluteString)
            }
            self.session = session
            request.presentAuthorizationViewController { _, error in
                Task { @MainActor in
                    if let error {
                        self.logger.error("failed to present: \(error)")
                        Log.add("SSO extension: failed to present: \(error)")
                        session.cancel()
                        return
                    }
                    self.loadViewIfNeeded()
                    await session.start(in: self.webView)
                }
            }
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
