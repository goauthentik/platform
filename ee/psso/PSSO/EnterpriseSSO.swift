import AuthenticationServices
import Bridge

extension AuthenticationViewController: ASAuthorizationProviderExtensionAuthorizationRequestHandler
{

    private func shouldSkip(request: ASAuthorizationProviderExtensionAuthorizationRequest) -> Bool {
        let callerBundle = request.callerBundleIdentifier
        if let exclusions = request.extensionData["ExcludedApps"] as? [String],
            exclusions.contains(callerBundle)
        {
            self.logger.info("Skipping for excluded bundle \(callerBundle)")
            return true
        }
        return false
    }

    public func beginAuthorization(
        with request: ASAuthorizationProviderExtensionAuthorizationRequest
    ) {
        self.logger.debug("SSOE:beginAuthorization URL \(request.url.absoluteString)")
        if self.shouldSkip(request: request) {
            request.doNotHandle()
            return
        }
        Task { await self.beginEndpointFlow(request) }
    }

    /// Renders a flow with an endpoint stage in the web view (see `EndpointFlowSession`).
    @MainActor
    private func beginEndpointFlow(_ request: ASAuthorizationProviderExtensionAuthorizationRequest)
        async
    {
        let mint: () async throws -> String = {
            guard let token = try await SysdBridge.shared.endpointFlowToken(url: request.url) else {
                throw URLError(.userAuthenticationRequired)
            }
            return token
        }
        // sysd only mints for endpoint flows; this token is unused and expires.
        do {
            _ = try await mint()
        } catch {
            self.logger.debug("not an endpoint flow: \(error)")
            request.doNotHandle()
            return
        }
        if await self.handOverPlatformSession(request) {
            return
        }
        self.logger.debug("rendering endpoint flow \(request.url.absoluteString)")
        self.endpointFlow = EndpointFlowSession(request: request, mintToken: mint)
        request.presentAuthorizationViewController { _, error in
            guard let error else { return }
            Task { @MainActor in
                self.logger.error("failed to present: \(error)")
                self.endpointFlow?.cancel()
                self.endpointFlow = nil
            }
        }
    }

    /// With Platform SSO set up, hands its session to the browser and skips the flow, sending the
    /// browser on to the flow's `next`. False when there's no valid session.
    @MainActor
    private func handOverPlatformSession(
        _ request: ASAuthorizationProviderExtensionAuthorizationRequest
    ) async -> Bool {
        // ponytail: assumes authentik at the root of the host; use the enrollment URL for subpaths.
        guard let loginManager = request.loginManager,
            let tokens = loginManager.ssoTokens,
            let session = tokens["session_key"] as? String,
            let origin = URL(string: "/", relativeTo: request.url)?.absoluteURL,
            // The session belongs to the instance Platform SSO signed in with; with several
            // domains enrolled, never send it to another one.
            let issuer = loginManager.loginConfiguration?.tokenEndpointURL,
            issuer.scheme == origin.scheme, issuer.host() == origin.host(),
            issuer.port == origin.port,
            await self.isValidSession(session, origin: origin)
        else {
            return false
        }
        var next = origin
        if let raw = request.url.valueOf("next"),
            let url = URL(string: raw, relativeTo: origin)?.absoluteURL,
            url.scheme == origin.scheme, url.host() == origin.host(), url.port == origin.port
        {
            next = url
        }
        var cookie = "authentik_session=\(session); Path=/; Secure; HttpOnly"
        // The session lives as long as the id_token; without it the browser drops the session
        // when it closes.
        if let idToken = tokens["id_token"] as? String,
            let exp = jwtClaims(idToken)?["exp"] as? TimeInterval
        {
            cookie += "; Max-Age=\(max(0, Int(exp - Date().timeIntervalSince1970)))"
        }
        guard
            let response = HTTPURLResponse(
                url: request.url, statusCode: 302, httpVersion: nil,
                headerFields: ["Location": next.absoluteString, "Set-Cookie": cookie])
        else {
            return false
        }
        self.logger.debug("handing over platform SSO session")
        request.complete(httpResponse: response, httpBody: nil)
        return true
    }

    /// Whether authentik still accepts `session`; a stale one would send the browser back here.
    private func isValidSession(_ session: String, origin: URL) async -> Bool {
        var req = URLRequest(url: origin.appending(path: "api/v3/core/users/me/"))
        req.httpShouldHandleCookies = false
        req.setValue("authentik_session=\(session)", forHTTPHeaderField: "Cookie")
        do {
            let (_, response) = try await URLSession(configuration: .ephemeral).data(for: req)
            return (response as? HTTPURLResponse)?.statusCode == 200
        } catch {
            self.logger.warning("failed to check platform SSO session: \(error)")
            return false
        }
    }
}
