package com.openless.app;

/**
 * Privileged UserService with typed operations for accessibility recovery,
 * paste-key injection, and input method switching.
 */
interface IOpenLessShizukuUserService {
    void destroy() = 16777114;

    /**
     * Best-effort read, merge, write, and verify enabled_accessibility_services.
     * Returns JSON: { "outcome": "...", "messageKey": "..." }.
     */
    String recoverAccessibilityService(String serviceComponent) = 1;

    /** Inject KEYCODE_PASTE (279) via shell input. */
    boolean injectPasteKey() = 2;

    /** Select an enabled input method by flattened component name. */
    boolean switchInputMethod(String imeId) = 3;
}
