import AuthenticationServices
import Bridge
import Cocoa
import OSLog
import WebKit

class AuthenticationViewController: NSViewController, WKNavigationDelegate {
    @IBOutlet var webView: WKWebView!
    @IBOutlet var cancelButton: NSButton!

    var logger: Logger = Logger(
        subsystem: Bundle.main.bundleIdentifier!, category: "AuthenticationViewController")

    var authorizationRequest: URL?
    var interactive: InteractiveAuth?
    // Set while rendering an endpoint flow for an Enterprise SSO request.
    var endpointFlow: EndpointFlowSession?

    override init(nibName nibNameOrNil: NSNib.Name?, bundle nibBundleOrNil: Bundle?) {
        super.init(nibName: nibNameOrNil, bundle: nibBundleOrNil)
        self.load()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        self.load()
    }

    deinit {
        self.unload()
    }

    private func load() {
        self.logger.debug("Load")
        Sentry.setup()
    }

    private func unload() {
        self.logger.debug("Unload")
        Sentry.flush()
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        // Ask the host for the XIB's design size; on macOS 26+ the host otherwise picks its own
        // (smaller) size. The XIB's constraints still let the view shrink if the host ignores this.
        self.preferredContentSize = self.view.frame.size
    }

    private var loggedSize: NSSize?

    override func viewDidLayout() {
        super.viewDidLayout()
        // Log the size the host gives us whenever it changes; the host decides it, not the XIB.
        let size = self.view.frame.size
        guard size != self.loggedSize else { return }
        self.loggedSize = size
        let fitting = self.view.fittingSize
        let window = self.view.window?.frame.size ?? .zero
        self.logger.debug(
            """
            Layout \(Int(size.width))x\(Int(size.height)), \
            wants \(Int(fitting.width))x\(Int(fitting.height)), \
            window \(Int(window.width))x\(Int(window.height))
            """)
    }

    override func viewDidAppear() {
        let appVersion = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String
        let systemVersion = ProcessInfo.processInfo.operatingSystemVersionString
        self.webView.customUserAgent =
            "authentik Platform/PSSO@\(appVersion ?? "dev") (OS \(systemVersion))"
        self.webView.navigationDelegate = self
        self.webView.isInspectable = true
        if let endpointFlow = self.endpointFlow {
            Task { await endpointFlow.start(in: self.webView) }
        } else if let url = authorizationRequest {
            self.logger.debug("navigating to URL")
            webView.load(URLRequest(url: url))
        }
    }

    override var nibName: NSNib.Name? {
        return NSNib.Name("AuthenticationViewController")
    }

    @IBAction func clickCancel(_: Any) {
        self.interactive?.cancelAuth()
        self.endpointFlow?.cancel()
        self.endpointFlow = nil
    }

    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction) async
        -> WKNavigationActionPolicy
    {
        self.logger.debug("Navigate \(String(describing: navigationAction.request.url))")
        if let endpointFlow = self.endpointFlow {
            return await endpointFlow.decide(webView, navigationAction)
        }
        guard let interactive = self.interactive else {
            return .allow
        }
        if let url = navigationAction.request.url,
            interactive.isFinishedURL(url: url)
        {
            self.logger.debug("Intercepted redirect: \(url.absoluteString)")
            if await interactive.resumeAuthorizationFlow(with: url) {
                return .cancel
            }
        }
        return await interactive.injectDTH(
            webView,
            decidePolicyFor: navigationAction,
        )
    }

}
