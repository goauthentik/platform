import UserNotifications

/// Decrypts the push (`enc`/`ct`) with each enrolled account's key and shows its title/body.
/// If nothing decrypts, the relay's generic alert is shown unchanged.
class NotificationService: UNNotificationServiceExtension {
    override func didReceive(
        _ request: UNNotificationRequest,
        withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void
    ) {
        guard let content = request.content.mutableCopy() as? UNMutableNotificationContent,
            let enc = content.userInfo["enc"] as? String,
            let ct = content.userInfo["ct"] as? String
        else {
            debug("Push without enc/ct", "\(request.content.userInfo.keys.map { "\($0)" })")
            contentHandler(request.content)
            return
        }
        let accounts = Account.loadAll()
        var errors: [String] = []
        for account in accounts {
            guard let key = account.encryptionKey else {
                errors.append("no key for \(account.deviceUUID.prefix(8))")
                continue
            }
            let push: PushPayload
            do {
                push = try openPush(privateKey: key, enc: enc, ciphertext: ct)
            } catch {
                errors.append("\(account.deviceUUID.prefix(8)): \(error)")
                continue
            }
            content.title = push.title
            content.body = push.body
            if push.kind == .mfa {
                content.userInfo["tx_id"] = push.txId
                content.userInfo["device_uuid"] = account.deviceUUID
                content.categoryIdentifier = "cat_authentik_push_authorization"
            } else {
                // The relay sets the approve/deny category on every push; notifications have no answer.
                content.categoryIdentifier = ""
                ActivityItem.append(
                    ActivityItem(
                        deviceUUID: account.deviceUUID, kind: .notification, title: push.title,
                        detail: push.body
                    ))
            }
            debug(
                "Push decrypted",
                "\(push.kind) at \(Date().formatted(date: .omitted, time: .standard))")
            contentHandler(content)
            return
        }
        debug("Push not decrypted", "\(accounts.count) accounts; \(errors.joined(separator: "; "))")
        contentHandler(content)
    }

    private func debug(_ title: String, _ detail: String) {
        Log.add("\(title): \(detail)")
    }
}
