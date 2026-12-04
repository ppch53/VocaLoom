package com.openless.app

import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.util.Log
import androidx.annotation.Keep
import androidx.core.content.FileProvider
import androidx.core.content.pm.PackageInfoCompat
import java.io.File
import java.util.concurrent.atomic.AtomicReference

@Keep
class VocaLoomUpdateFileProvider : FileProvider()

/** Triggers system package installer for a downloaded APK via FileProvider. */
@Keep
object OpenLessUpdateInstaller {
    private const val APPLICATION_ID = "com.vocaloom.app"
    private data class PendingInstall(val apkPath: String, val version: String)
    private val awaitingPermission = AtomicReference<PendingInstall?>(null)

    @Keep
    @JvmStatic
    @Suppress("DEPRECATION")
    fun installedRelease(context: Context): String? {
        if (context.packageName != APPLICATION_ID) return null
        val installed = context.packageManager.getPackageInfo(APPLICATION_ID, 0)
        val name = installed.versionName ?: return null
        return "$name\n${PackageInfoCompat.getLongVersionCode(installed)}"
    }

    @Keep
    @JvmStatic
    @Suppress("DEPRECATION")
    fun matchesInstalledApp(context: Context, apkPath: String, expectedVersion: String): Boolean {
        if (context.packageName != APPLICATION_ID) return false
        val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            PackageManager.GET_SIGNING_CERTIFICATES
        } else {
            PackageManager.GET_SIGNATURES
        }
        val manager = context.packageManager
        val bundle = manager.getPackageArchiveInfo(apkPath, flags) ?: return false
        val installed = manager.getPackageInfo(APPLICATION_ID, flags)
        val installedSigners = signers(installed)
        return bundle.packageName == APPLICATION_ID && bundle.versionName == expectedVersion &&
            PackageInfoCompat.getLongVersionCode(bundle) > PackageInfoCompat.getLongVersionCode(installed) &&
            installedSigners.isNotEmpty() && installedSigners == signers(bundle)
    }

    @Suppress("DEPRECATION")
    private fun signers(info: PackageInfo): Set<String> {
        val signatures = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            info.signingInfo?.apkContentsSigners
        } else {
            info.signatures
        }
        return signatures.orEmpty().map { it.toCharsString() }.toSet()
    }

    @Keep
    @JvmStatic
    fun installApk(context: Context, apkPath: String, version: String): Boolean {
        val apkFile = File(apkPath)
        if (context.packageName != APPLICATION_ID || !apkFile.isFile) {
            return false
        }
        if (
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
                !context.packageManager.canRequestPackageInstalls()
        ) {
            val intent =
                Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES).apply {
                    data = Uri.parse("package:${context.packageName}")
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
            val pending = PendingInstall(apkPath, version)
            awaitingPermission.set(pending)
            try {
                context.startActivity(intent)
            } catch (error: RuntimeException) {
                awaitingPermission.compareAndSet(pending, null)
                throw error
            }
            return false
        }
        awaitingPermission.set(null)
        openInstaller(context, apkFile)
        return true
    }

    fun resumeAfterPermissionSettings(context: Context) {
        val pending = awaitingPermission.getAndSet(null) ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !context.packageManager.canRequestPackageInstalls()
        ) return
        runCatching {
            if (matchesInstalledApp(context, pending.apkPath, pending.version)) {
                openInstaller(context, File(pending.apkPath))
            }
        }.onFailure { error ->
            Log.w("VocaLoomUpdate", "Could not reopen package installer", error)
        }
    }

    private fun openInstaller(context: Context, apkFile: File) {
        val authority = "${context.packageName}.vocaloom.updates"
        val uri: Uri = FileProvider.getUriForFile(context, authority, apkFile)
        val install =
            Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            }
        context.startActivity(install)
    }
}
