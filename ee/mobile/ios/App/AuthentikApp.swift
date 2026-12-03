import FirebaseCore
import FirebaseInstallations
import FirebaseMessaging
import Sentry
import SwiftUI
import UserNotifications

@main
struct AuthentikApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) var delegate
    @StateObject private var model = Model.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            ContentView()
                .environmentObject(model)
                .onOpenURL { model.addAccount(uri: $0.absoluteString) }
                // Catch requests whose push never arrived.
                .onChange(of: phase) { if phase == .active { Task { await model.refresh() } } }
        }
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate,
    MessagingDelegate
{
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions _: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        // GoogleService-Info.plist (drop it into App/ before xcodegen) isn't committed; without it the app runs but gets no pushes.
        if Bundle.main.path(forResource: "GoogleService-Info", ofType: "plist") != nil {
            FirebaseApp.configure()
            Messaging.messaging().delegate = self
        }
        // Bar buttons (e.g. Back) sit on the orange bar.
        UINavigationBar.appearance().tintColor = .white
        SentrySDK.start { options in
            // Same project as the rest of authentik-platform (ak-meta, ee/psso, browser-ext).
            options.dsn =
                "https://c83cdbb55c9bd568ecfa275932b6de17@o4504163616882688.ingest.us.sentry.io/4509208005312512"
            options.sendDefaultPii = false
            options.releaseName =
                "ak-platform-ee-mobile-ios@\(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "dev")"
            #if DEBUG
                options.environment = "development"
            #endif
        }
        UNUserNotificationCenter.current().delegate = self
        // Lock screen answers. Both open the app: signing needs Face ID, which can't prompt in the background.
        UNUserNotificationCenter.current().setNotificationCategories([
            UNNotificationCategory(
                identifier: "cat_authentik_push_authorization",
                actions: [
                    UNNotificationAction(
                        identifier: "accept", title: "Yes, It's Me",
                        options: [.foreground, .authenticationRequired],
                        icon: UNNotificationActionIcon(systemImageName: "faceid")
                    ),
                    UNNotificationAction(
                        identifier: "deny", title: "No, It's Not Me",
                        options: [.foreground, .destructive],
                        icon: UNNotificationActionIcon(systemImageName: "xmark.circle")
                    ),
                ],
                intentIdentifiers: []
            )
        ])
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) {
            _, _ in
        }
        application.registerForRemoteNotifications()
        return true
    }

    func application(_: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data)
    {
        Messaging.messaging().apnsToken = token
    }

    nonisolated func messaging(_: Messaging, didReceiveRegistrationToken token: String?) {
        guard let token else { return }
        // A new installation ID always comes with a new token, so this also catches FID changes.
        Task { @MainActor in
            let fid = (try? await Installations.installations().installationID()) ?? ""
            Model.shared.pushTokenChanged(token, installationID: fid)
        }
    }

    // Completion-handler variants on purpose: the async ones complete off the main thread, which
    // trips a UIKit assertion when a notification tap cold-launches the app.
    func userNotificationCenter(
        _: UNUserNotificationCenter, willPresent _: UNNotification,
        withCompletionHandler completionHandler:
            @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .sound])
    }

    func userNotificationCenter(
        _: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        defer { completionHandler() }
        let info = response.notification.request.content.userInfo
        guard let tx = info["tx_id"] as? String, let device = info["device_uuid"] as? String else {
            Log.add(
                "Tap without tx_id: \(info.keys.map { "\($0)" }), action \(response.actionIdentifier)"
            )
            return
        }
        let answer: Bool? =
            switch response.actionIdentifier {
            case "accept": true
            case "deny": false
            default: nil
            }
        Log.add("Tap: action \(response.actionIdentifier), tx \(tx.prefix(8))")
        MainActor.assumeIsolated { Model.shared.open(txId: tx, deviceUUID: device, answer: answer) }
    }
}
