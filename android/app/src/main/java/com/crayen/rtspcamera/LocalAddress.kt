package com.crayen.rtspcamera

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import java.net.Inet4Address
import java.net.NetworkInterface
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOn

/** This phone's address on the local network, or null without one. */
fun localAddress(context: Context): Flow<String?> = callbackFlow {
    val connectivity = context.getSystemService(ConnectivityManager::class.java)
    val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            trySend(findLocalAddress())
        }

        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            trySend(findLocalAddress())
        }

        override fun onLost(network: Network) {
            trySend(findLocalAddress())
        }
    }
    trySend(findLocalAddress())
    val request = NetworkRequest.Builder()
        .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        .build()
    connectivity.registerNetworkCallback(request, callback)
    awaitClose { connectivity.unregisterNetworkCallback(callback) }
}.conflate().distinctUntilChanged().flowOn(Dispatchers.IO)

private fun findLocalAddress(): String? {
    // Wi-Fi first, then cable and the phone's own hotspot. Mobile data and
    // VPNs are not places viewers could reach.
    val preferred = listOf("wlan", "eth", "swlan", "ap", "usb", "rndis")
    val interfaces = runCatching { NetworkInterface.getNetworkInterfaces()?.toList().orEmpty() }
        .getOrDefault(emptyList())
    return interfaces
        .filter { device -> runCatching { device.isUp && !device.isLoopback }.getOrDefault(false) }
        .mapNotNull { device ->
            val rank = preferred.indexOfFirst { device.name.startsWith(it) }
            val address = device.inetAddresses.toList()
                .firstOrNull { it is Inet4Address && !it.isLinkLocalAddress }
            if (rank < 0 || address == null) null else rank to address.hostAddress
        }
        .minByOrNull { it.first }
        ?.second
}
