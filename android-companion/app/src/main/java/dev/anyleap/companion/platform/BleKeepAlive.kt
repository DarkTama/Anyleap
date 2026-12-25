package dev.anyleap.companion.platform

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothManager
import android.bluetooth.le.BluetoothLeScanner
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Build
import android.os.ParcelUuid
import android.util.Log
import androidx.core.content.ContextCompat
import dev.anyleap.companion.data.bleKeepAliveMayRun
import java.util.UUID

private const val TAG = "AnyLeapLink"
private val KEEP_ALIVE_UUID = ParcelUuid(UUID.fromString("0000fe99-0000-1000-8000-00805f9b34fb"))

/**
 * Holds a hardware-offloaded, filtered low-power BLE scan while [LinkService] is active.
 * Keeps the service UID exempt from aggressive OEM background process freezers during Doze.
 */
class BleKeepAlive(private val context: Context) {
    private var receiverRegistered = false
    private var scanActive = false

    private val callback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult?) = Unit
        override fun onScanFailed(errorCode: Int) {
            scanActive = false
            Log.w(TAG, "ble keep-alive failed error=$errorCode")
        }
    }

    private val btStateReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != BluetoothAdapter.ACTION_STATE_CHANGED) return
            when (intent.getIntExtra(BluetoothAdapter.EXTRA_STATE, BluetoothAdapter.ERROR)) {
                BluetoothAdapter.STATE_ON -> refresh()
                BluetoothAdapter.STATE_OFF, BluetoothAdapter.STATE_TURNING_OFF -> {
                    scanActive = false
                    Log.i(TAG, "ble keep-alive paused (bluetooth off)")
                }
            }
        }
    }

    fun start() {
        if (!receiverRegistered) {
            ContextCompat.registerReceiver(
                context,
                btStateReceiver,
                IntentFilter(BluetoothAdapter.ACTION_STATE_CHANGED),
                ContextCompat.RECEIVER_NOT_EXPORTED,
            )
            receiverRegistered = true
        }
        refresh()
    }

    fun refresh() {
        if (!hasScanPermission()) {
            Log.i(TAG, "ble keep-alive skipped (no permission)")
            return
        }
        val adapter = context.getSystemService(BluetoothManager::class.java)?.adapter
        val scanner = adapter?.bluetoothLeScanner
        if (adapter == null || !adapter.isEnabled || scanner == null) {
            scanActive = false
            Log.i(TAG, "ble keep-alive skipped (bluetooth off)")
            return
        }
        if (scanActive) return
        startScan(scanner)
    }

    fun stop() {
        if (receiverRegistered) {
            try {
                context.unregisterReceiver(btStateReceiver)
            } catch (_: IllegalArgumentException) {
            }
            receiverRegistered = false
        }
        if (scanActive && hasScanPermission()) {
            val scanner = context.getSystemService(BluetoothManager::class.java)?.adapter?.bluetoothLeScanner
            if (scanner != null) stopScan(scanner)
        }
        scanActive = false
    }

    @SuppressLint("MissingPermission")
    private fun startScan(scanner: BluetoothLeScanner) {
        try {
            val filters = listOf(ScanFilter.Builder().setServiceUuid(KEEP_ALIVE_UUID).build())
            val settings = ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_POWER).build()
            scanner.startScan(filters, settings, callback)
            scanActive = true
            Log.i(TAG, "ble keep-alive started")
        } catch (e: Exception) {
            scanActive = false
            Log.w(TAG, "ble keep-alive skipped (${e.javaClass.simpleName})")
        }
    }

    @SuppressLint("MissingPermission")
    private fun stopScan(scanner: BluetoothLeScanner) {
        try {
            scanner.stopScan(callback)
            Log.i(TAG, "ble keep-alive stopped")
        } catch (_: Exception) {
        }
    }

    private fun hasScanPermission(): Boolean {
        val granted = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.BLUETOOTH_SCAN) == PackageManager.PERMISSION_GRANTED
        return bleKeepAliveMayRun(Build.VERSION.SDK_INT, granted)
    }
}
