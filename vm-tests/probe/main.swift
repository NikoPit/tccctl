import ApplicationServices
import AVFoundation
import Foundation

func status(for type: AVMediaType) -> String {
    switch AVCaptureDevice.authorizationStatus(for: type) {
    case .notDetermined: return "notDetermined"
    case .restricted: return "restricted"
    case .denied: return "denied"
    case .authorized: return "authorized"
    @unknown default:
        fatalError("Unsupported authorization status for \(type)")
    }
}

// Launch once without a permission to register the app with Launch Services.
// Even a preflight AX query can cause macOS to record a denial.
switch CommandLine.arguments.dropFirst().first {
case nil:
    guard let id = Bundle.main.bundleIdentifier else { fatalError("Missing bundle ID") }
    print(id)
case "camera": print(status(for: .video))
case "microphone": print(status(for: .audio))
case "accessibility": print(AXIsProcessTrusted())
default: fatalError("Unsupported permission")
}
