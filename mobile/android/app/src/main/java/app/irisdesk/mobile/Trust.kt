package app.irisdesk.mobile

import android.content.Context
import android.util.AtomicFile
import android.util.Base64
import java.io.File
import java.security.KeyStore
import javax.net.ssl.TrustManagerFactory
import javax.net.ssl.X509TrustManager

/** MiniRTC links OpenSSL, which does not automatically read Android's trust store. */
internal fun exportSystemRoots(context: Context): ByteArray {
    val factory = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm())
    factory.init(null as KeyStore?)
    val roots = factory.trustManagers.filterIsInstance<X509TrustManager>()
        .flatMap { it.acceptedIssuers.asList() }
    check(roots.isNotEmpty())

    val file = AtomicFile(File(context.noBackupFilesDir, "system-roots.pem"))
    val stream = file.startWrite()
    try {
        val writer = stream.bufferedWriter(Charsets.US_ASCII)
        for (cert in roots) {
            writer.appendLine("-----BEGIN CERTIFICATE-----")
            Base64.encodeToString(cert.encoded, Base64.NO_WRAP)
                .chunked(64).forEach { line -> writer.appendLine(line) }
            writer.appendLine("-----END CERTIFICATE-----")
        }
        writer.flush()
        file.finishWrite(stream)
    } catch (cause: Throwable) {
        file.failWrite(stream)
        throw cause
    }
    return file.baseFile.absolutePath.encodeToByteArray()
}
