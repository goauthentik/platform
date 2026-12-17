import AuthenticationServices
import WebKit

/// Renders a flow with an endpoint stage for an SSO extension request in a web view, proving the
/// device with a signed token in a cookie, and hands back to the browser as soon as the flow
/// redirects anywhere that isn't a flow on the same origin. Shared by the macOS and iOS extensions;
/// only how the token is minted differs.
@MainActor
final class EndpointFlowSession {
    // Must match the cookie the endpoint stage reads.
    static let cookieName = "authentik_platform_endpoint"

    let request: ASAuthorizationProviderExtensionAuthorizationRequest
    /// Mints a fresh, single-use device token for the flow.
    private let mintToken: () async throws -> String
    private var finished = false

    init(
        request: ASAuthorizationProviderExtensionAuthorizationRequest,
        mintToken: @escaping () async throws -> String
    ) {
        self.request = request
        self.mintToken = mintToken
    }

    func start(in webView: WKWebView) async {
        do {
            try await self.setToken(in: webView)
        } catch {
            #if os(iOS)
                Log.add("SSO extension: signing the device token failed: \(error)")
            #endif
            self.cancel()
            return
        }
        webView.load(URLRequest(url: self.request.url))
    }

    /// Lets the browser load the flow itself, without device trust.
    func cancel() {
        guard !self.finished else { return }
        self.finished = true
        self.request.doNotHandle()
    }

    func decide(_ webView: WKWebView, _ action: WKNavigationAction) async
        -> WKNavigationActionPolicy
    {
        guard let url = action.request.url, action.targetFrame?.isMainFrame ?? false else {
            return .allow
        }
        if !self.isFlow(url) {
            await self.complete(webView, next: url)
            return .cancel
        }
        // Each token is single-use; give every flow page load its own.
        if (try? await self.setToken(in: webView)) == nil {
            self.cancel()
            return .cancel
        }
        return .allow
    }

    private func isFlow(_ url: URL) -> Bool {
        let base = self.request.url
        return url.scheme == base.scheme && url.host() == base.host() && url.port == base.port
            && url.path().starts(with: "/if/flow/")
    }

    private func setToken(in webView: WKWebView) async throws {
        let token = try await self.mintToken()
        guard let host = self.request.url.host(),
            let cookie = HTTPCookie(properties: [
                .name: EndpointFlowSession.cookieName,
                .value: token,
                .domain: host,
                .path: "/",
                .secure: "TRUE",
                .expires: Date().addingTimeInterval(300),
            ])
        else {
            throw URLError(.badURL)
        }
        await webView.configuration.websiteDataStore.httpCookieStore.setCookie(cookie)
    }

    /// Hands the session from the web view to the browser and sends it on to `next`.
    private func complete(_ webView: WKWebView, next: URL) async {
        guard !self.finished else { return }
        self.finished = true
        var headers = ["Location": next.absoluteString]
        let cookies = await webView.configuration.websiteDataStore.httpCookieStore.allCookies()
        // ponytail: only the session cookie is handed over, which is all authentik needs.
        if let session = cookies.first(where: {
            $0.name == "authentik_session"
                && self.request.url.host()?.hasSuffix($0.domain.trimmingCharacters(in: ["."]))
                    == true
        }) {
            var cookie = "authentik_session=\(session.value); Path=/; Secure; HttpOnly"
            // Keep authentik's session lifetime; without it the browser drops the session
            // when it closes.
            if let expires = session.expiresDate {
                cookie += "; Max-Age=\(max(0, Int(expires.timeIntervalSinceNow)))"
            }
            if let sameSite = session.sameSitePolicy {
                cookie += "; SameSite=\(sameSite.rawValue)"
            }
            headers["Set-Cookie"] = cookie
        }
        guard
            let response = HTTPURLResponse(
                url: self.request.url, statusCode: 302, httpVersion: nil, headerFields: headers)
        else {
            self.request.doNotHandle()
            return
        }
        self.request.complete(httpResponse: response, httpBody: nil)
    }
}
