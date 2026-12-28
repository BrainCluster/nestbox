package org.nestbox.app.adb

import android.os.Build
import io.github.muntashirakon.adb.AbsAdbConnectionManager
import org.bouncycastle.asn1.x500.X500Name
import org.bouncycastle.cert.jcajce.JcaX509CertificateConverter
import org.bouncycastle.cert.jcajce.JcaX509v3CertificateBuilder
import org.bouncycastle.operator.jcajce.JcaContentSignerBuilder
import java.math.BigInteger
import java.security.KeyPairGenerator
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.cert.Certificate
import java.security.cert.X509Certificate
import java.util.Date
import java.util.concurrent.TimeUnit

/**
 * One ADB client identity for a Wireless debugging pairing with this phone's
 * own adbd: a fresh RSA key and a self-signed certificate for this attempt
 * only. Nothing is written to disk; when the attempt is over the object is
 * dropped, so Nestbox keeps no ADB key afterwards. A later fix pairs again.
 *
 * The certificate is made with BouncyCastle, which libadb already uses for
 * its crypto (Apache-2.0 / MIT-style Bouncy Castle licence) instead of the
 * GPL sun-security-android library.
 */
class NestboxAdb private constructor(
    private val privateKey: PrivateKey,
    private val certificate: Certificate,
) : AbsAdbConnectionManager() {
    init {
        setApi(Build.VERSION.SDK_INT)
        setTimeout(10, TimeUnit.SECONDS)
    }

    override fun getPrivateKey(): PrivateKey = privateKey

    override fun getCertificate(): Certificate = certificate

    override fun getDeviceName(): String = "Nestbox"

    companion object {
        /** A new identity; its key exists only in this object's memory. */
        fun newIdentity(): NestboxAdb {
            val generator = KeyPairGenerator.getInstance("RSA").apply { initialize(2048, SecureRandom()) }
            val pair = generator.generateKeyPair()
            val now = System.currentTimeMillis()
            val name = X500Name("CN=Nestbox")
            val builder = JcaX509v3CertificateBuilder(
                name,
                BigInteger(64, SecureRandom()).abs(),
                Date(now - 60_000),
                Date(now + 24L * 60 * 60 * 1000),
                name,
                pair.public,
            )
            val signer = JcaContentSignerBuilder("SHA256withRSA").build(pair.private)
            val certificate: X509Certificate = JcaX509CertificateConverter().getCertificate(builder.build(signer))
            return NestboxAdb(pair.private, certificate)
        }
    }
}
