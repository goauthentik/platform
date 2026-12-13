import AuthenticationServices
import Bridge

extension AuthenticationViewController: ASAuthorizationProviderExtensionAuthorizationRequestHandler
{

    static let ssoExtURLPath = "/endpoint/agent/apple_ssoext/"
    static let queryChallenge = "challenge"
    static let queryResponse = "response"

    private func shouldSkip(request: ASAuthorizationProviderExtensionAuthorizationRequest) -> Bool {
        //        if !(request.loginManager?.isDeviceRegistered ?? false)
        //            || !(request.loginManager?.isUserRegistered ?? false)
        //        {
        //            self.logger.info("SSOE: Skipping due to unregistered user or device")
        //            return true
        //        }
        let callerBundle = request.callerBundleIdentifier
        if let exclusions = request.extensionData["ExcludedApps"] as? [String],
            exclusions.contains(callerBundle)
        {
            self.logger.info("SSOE: Skipping for excluded bundle \(callerBundle)")
            return true
        }
        if request.loginManager == nil {
            self.logger.info("SSOE: No login manager, skipping")
            return true
        }
        //        guard let base = URL(string: config.BaseURL) else {
        //            self.logger.info("SSOE: Unable to parse base URL")
        //            return true
        //        }
        //        if request.url.scheme != base.scheme
        //            || request.url
        //                .host()
        //                != base
        //                .host()
        //            || !request.url.path().starts(with: base.path())
        //        {
        //            self.logger.info("SSOE: Skipping due to mismatching base URL")
        //            return true
        //        }
        if request.url.valueOf(AuthenticationViewController.queryResponse) != nil {
            self.logger.info("SSOE: Skipping due to existing response")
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
        // TODO: Subpath
        if request.url.path() != AuthenticationViewController.ssoExtURLPath {
            Task { await self.beginEndpointFlow(request) }
            return
        }
        guard let challenge = request.url.valueOf(AuthenticationViewController.queryChallenge)
        else {
            self.logger.debug("SSOE: no challenge")
            request.doNotHandle()
            return
        }
        Task {
            do {
                let header = try await SysdBridge.shared.platformSignedEndpointHeader(
                    challenge: challenge
                )
                let url = request.url.appending(
                    queryItems: [
                        URLQueryItem(
                            name: AuthenticationViewController.queryResponse, value: header)
                    ]
                )
                let headers: [String: String] = [
                    "Location": url.absoluteString
                ]
                if let response = HTTPURLResponse.init(
                    url: request.url, statusCode: 302, httpVersion: nil, headerFields: headers)
                {
                    request.complete(httpResponse: response, httpBody: nil)
                }
            } catch {
                self.logger.error("failed to register: \(String(describing: error), privacy: .public)")
                request.doNotHandle()
                return
            }
        }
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
            self.logger.debug("SSOE: not an endpoint flow: \(error)")
            request.doNotHandle()
            return
        }
        self.logger.debug("SSOE: rendering endpoint flow \(request.url.absoluteString)")
        self.endpointFlow = EndpointFlowSession(request: request, mintToken: mint)
        request.presentAuthorizationViewController { _, error in
            guard let error else { return }
            Task { @MainActor in
                self.logger.error("SSOE: failed to present: \(error)")
                self.endpointFlow?.cancel()
                self.endpointFlow = nil
            }
        }
    }

    private func injectSession(
        with request: ASAuthorizationProviderExtensionAuthorizationRequest
    ) -> Bool {
        let sessionKey = request.loginManager?.ssoTokens?["session_key"]
        if let sk = sessionKey as? String {
            self.logger.debug("SSOE: Injecting session \(sk)")
            let url = request.url.appending(queryItems: [URLQueryItem(name: "ak-ssoe", value: "1")])
            let headers: [String: String] = [
                "Location": url.absoluteString,
                "Set-Cookie": "authentik_session=\(sk); Path=/; Secure; HttpOnly",
            ]
            if let response = HTTPURLResponse.init(
                url: request.url, statusCode: 302, httpVersion: nil, headerFields: headers)
            {
                request.complete(httpResponse: response, httpBody: nil)
                return true
            }
        }
        return false
    }
}
