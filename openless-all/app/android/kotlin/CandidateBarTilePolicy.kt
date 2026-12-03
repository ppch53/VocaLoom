package com.openless.app

internal object CandidateBarTilePolicy {
    fun isOwnIme(defaultIme: String?, ownPackageName: String): Boolean =
        defaultIme?.startsWith("$ownPackageName/") == true

    fun shouldShowTile(
        enabled: Boolean,
        imeTop: Int?,
        imeBottom: Int?,
        defaultIme: String?,
        ownPackageName: String,
        sensitiveOrPassword: Boolean,
    ): Boolean = enabled && imeTop != null && imeBottom != null && imeBottom > imeTop &&
        !defaultIme.isNullOrBlank() && !isOwnIme(defaultIme, ownPackageName) && !sensitiveOrPassword

    fun computeTileTopPx(
        imeTopPx: Int,
        insetTopPx: Int,
        offsetPx: Int,
        minTopPx: Int,
        maxTopPx: Int,
    ): Int = (imeTopPx.toLong() + insetTopPx + offsetPx)
        .coerceIn(minTopPx.toLong(), maxTopPx.toLong()).toInt()
}
