package com.openless.app

import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.os.IBinder
import android.util.Log
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.locks.ReentrantLock
import rikka.shizuku.Shizuku

/**
 * Binds the Shizuku UserService for synchronous privileged operations. Recovery calls are
 * serialized. Paste / IME-switch connections stay cached across calls and reconnect after
 * binder death instead of cold-binding on every switch.
 */
internal object OpenLessShizukuUserServiceClient {
    private const val TAG = "OpenLessShizukuClient"
    private const val BIND_TIMEOUT_MS = 8_000L
    private const val SERVICE_VERSION = 4
    private const val USER_SERVICE_PROCESS_SUFFIX = "shizuku"
    private const val PASTE_SERVICE_PROCESS_SUFFIX = "paste"

    private val recoveryLock = ReentrantLock()
    private val pasteLock = ReentrantLock()
    private val userLock = ReentrantLock()

    @Volatile private var recoveryInProgress = false
    @Volatile private var binderDeathHooked = false

    private val pasteCache = CachedUserService()
    private val userCache = CachedUserService()

    fun <T> withService(context: Context, block: (IOpenLessShizukuUserService) -> T): T? {
        return withCachedService(
            context = context,
            daemon = false,
            processNameSuffix = USER_SERVICE_PROCESS_SUFFIX,
            tag = "openless_shizuku",
            cache = userCache,
            lock = userLock,
            block = block,
        )
    }

    /**
     * Paste injection and input method switching use a daemon UserService to avoid
     * LoadedApk.makeApplicationInner NPEs in the non-daemon process on MTK/Xiaomi ROMs.
     */
    fun <T> withPasteService(context: Context, block: (IOpenLessShizukuUserService) -> T): T? {
        return withCachedService(
            context = context,
            daemon = true,
            processNameSuffix = PASTE_SERVICE_PROCESS_SUFFIX,
            tag = "openless_paste",
            cache = pasteCache,
            lock = pasteLock,
            block = block,
        )
    }

    private fun <T> withCachedService(
        context: Context,
        daemon: Boolean,
        processNameSuffix: String,
        tag: String,
        cache: CachedUserService,
        lock: ReentrantLock,
        block: (IOpenLessShizukuUserService) -> T,
    ): T? {
        if (!Shizuku.pingBinder()) {
            cache.clear()
            return null
        }
        hookBinderDeath()
        lock.lock()
        try {
            val live = cache.service?.takeIf { cache.binder?.isBinderAlive == true }
            val service = live ?: bindAndCache(context, daemon, processNameSuffix, tag, cache) ?: return null
            return try {
                block(service)
            } catch (error: Throwable) {
                Log.w(TAG, "UserService call failed tag=$tag daemon=$daemon", error)
                cache.clear()
                null
            }
        } finally {
            lock.unlock()
        }
    }

    private fun bindAndCache(
        context: Context,
        daemon: Boolean,
        processNameSuffix: String,
        tag: String,
        cache: CachedUserService,
    ): IOpenLessShizukuUserService? {
        cache.clear()
        val component =
            ComponentName(context.packageName, OpenLessShizukuUserService::class.java.name)
        val args =
            Shizuku.UserServiceArgs(component)
                .daemon(daemon)
                .processNameSuffix(processNameSuffix)
                .version(SERVICE_VERSION)
                .tag(tag)

        val latch = CountDownLatch(1)
        val binderRef = AtomicReference<IBinder?>(null)
        val connection =
            object : ServiceConnection {
                override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
                    binderRef.set(binder)
                    latch.countDown()
                }

                override fun onServiceDisconnected(name: ComponentName?) {
                    cache.clear()
                }
            }

        return try {
            Shizuku.bindUserService(args, connection)
            if (!latch.await(BIND_TIMEOUT_MS, TimeUnit.MILLISECONDS)) {
                Log.w(TAG, "UserService bind timed out tag=$tag daemon=$daemon")
                runCatching { Shizuku.unbindUserService(args, connection, true) }
                return null
            }
            val binder = binderRef.get() ?: return null
            val service = IOpenLessShizukuUserService.Stub.asInterface(binder) ?: return null
            val deathRecipient = IBinder.DeathRecipient { cache.clear() }
            runCatching { binder.linkToDeath(deathRecipient, 0) }
            cache.store(args, connection, binder, service, deathRecipient)
            service
        } catch (error: Throwable) {
            Log.w(TAG, "UserService bind failed tag=$tag daemon=$daemon", error)
            runCatching { Shizuku.unbindUserService(args, connection, true) }
            null
        }
    }

    private fun hookBinderDeath() {
        if (binderDeathHooked) return
        synchronized(this) {
            if (binderDeathHooked) return
            runCatching {
                Shizuku.addBinderDeadListener {
                    pasteCache.clear()
                    userCache.clear()
                }
            }
            binderDeathHooked = true
        }
    }

    fun <T> withRecoveryLock(block: () -> T): T? {
        if (!recoveryLock.tryLock()) {
            return null
        }
        return try {
            if (recoveryInProgress) {
                null
            } else {
                recoveryInProgress = true
                try {
                    block()
                } finally {
                    recoveryInProgress = false
                }
            }
        } finally {
            recoveryLock.unlock()
        }
    }

    fun isRecoveryInProgress(): Boolean = recoveryInProgress

    private class CachedUserService {
        @Volatile var args: Shizuku.UserServiceArgs? = null
        @Volatile var connection: ServiceConnection? = null
        @Volatile var binder: IBinder? = null
        @Volatile var service: IOpenLessShizukuUserService? = null
        @Volatile var deathRecipient: IBinder.DeathRecipient? = null

        fun store(
            args: Shizuku.UserServiceArgs,
            connection: ServiceConnection,
            binder: IBinder,
            service: IOpenLessShizukuUserService,
            deathRecipient: IBinder.DeathRecipient,
        ) {
            this.args = args
            this.connection = connection
            this.binder = binder
            this.service = service
            this.deathRecipient = deathRecipient
        }

        fun clear() {
            val currentBinder = binder
            val recipient = deathRecipient
            val currentArgs = args
            val currentConnection = connection
            binder = null
            service = null
            deathRecipient = null
            args = null
            connection = null
            if (currentBinder != null && recipient != null) {
                runCatching { currentBinder.unlinkToDeath(recipient, 0) }
            }
            if (currentArgs != null && currentConnection != null) {
                try {
                    Shizuku.unbindUserService(currentArgs, currentConnection, true)
                } catch (error: Throwable) {
                    Log.w(TAG, "UserService unbind failed", error)
                }
            }
        }
    }
}
