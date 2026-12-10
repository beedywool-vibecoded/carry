package casa.mignon.carry.core

import java.security.SecureRandom
import java.time.Instant
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter

object Ids {
    private val random = SecureRandom()
    private const val ALPHABET = "abcdefghijklmnopqrstuvwxyz0123456789"
    private val STAMP = DateTimeFormatter.ofPattern("yyyyMMdd'T'HHmmss'Z'").withZone(ZoneOffset.UTC)

    /** A sync or device id: [a-z0-9], 6 to 12 characters (docs/sync.md) */
    fun random(length: Int = 8): String = buildString { repeat(length) { append(ALPHABET[random.nextInt(ALPHABET.length)]) } }

    /** `<UTC yyyymmddTHHMMSSZ>-<deviceId>` */
    fun version(now: Long, device: String): String = STAMP.format(Instant.ofEpochMilli(now)) + "-" + device

    /** A version id not in [taken]: two runs in the same second step a second ahead */
    fun freshVersion(now: Long, device: String, taken: Collection<String>): String {
        var t = now
        while (true) {
            val id = version(t, device)
            if (id !in taken) return id
            t += 1000
        }
    }
}
