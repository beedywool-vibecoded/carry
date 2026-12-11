package casa.mignon.carry.core

/** The codes the UI acts on (web/src/lib/bridge.ts `ErrorCode`). */
enum class ErrorCode(val id: String) {
    AUTH("auth"),
    OFFLINE("offline"),
    SPACE("space"),
    ACCESS("access"),
    BUSY("busy"),
    CANCELLED("cancelled"),
    /** An encrypted sync's passphrase is needed, or was wrong (docs/options.md §7) */
    LOCKED("locked"),
    IO("io"),
}

/**
 * Every failure that reaches the UI. The message is shown as is, so it is written for people,
 * sentence case, ending with a period (docs/sync.md, "Errors written for people").
 */
class CarryException(val code: ErrorCode, message: String, cause: Throwable? = null) : Exception(message, cause)
