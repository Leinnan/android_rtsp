package com.crayen.rtspcamera.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.crayen.rtspcamera.PictureOrientation
import com.crayen.rtspcamera.R
import com.crayen.rtspcamera.Resolution
import com.crayen.rtspcamera.Settings

/** Edits a copy of [settings]; nothing applies before it is saved. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsSheet(
    settings: Settings,
    running: Boolean,
    onSave: (Settings) -> Unit,
    onDismiss: () -> Unit,
) {
    var name by rememberSaveable { mutableStateOf(settings.name) }
    var resolution by rememberSaveable { mutableStateOf(settings.resolution) }
    var fps by rememberSaveable { mutableIntStateOf(settings.fps) }
    var bitrate by rememberSaveable { mutableIntStateOf(settings.bitrate) }
    var orientation by rememberSaveable { mutableStateOf(settings.orientation) }
    var microphone by rememberSaveable { mutableStateOf(settings.microphone) }
    var talkback by rememberSaveable { mutableStateOf(settings.talkback) }
    var discovery by rememberSaveable { mutableStateOf(settings.discovery) }
    var keepScreenOn by rememberSaveable { mutableStateOf(settings.keepScreenOn) }
    var standbyWhenIdle by rememberSaveable { mutableStateOf(settings.standbyWhenIdle) }
    var rawUsername by rememberSaveable { mutableStateOf(settings.username) }
    var password by rememberSaveable { mutableStateOf(settings.password) }
    var port by rememberSaveable { mutableStateOf(settings.port.toString()) }
    val portNumber = port.toIntOrNull()?.takeIf(Settings::isPortAllowed)
    // A colon would end the username in an address and in the login.
    val username = rawUsername.trim()
    val usernameError = when {
        username.isEmpty() -> R.string.required
        ':' in username -> R.string.username_invalid_colon
        else -> null
    }
    val valid = name.isNotBlank() && usernameError == null &&
        password.isNotEmpty() && portNumber != null

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            Modifier
                .verticalScroll(rememberScrollState())
                .imePadding()
                .padding(horizontal = 24.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(stringResource(R.string.settings), style = MaterialTheme.typography.headlineSmall)

            Field(
                R.string.camera_name,
                name,
                if (name.isBlank()) R.string.required else null,
            ) { name = it }
            Choice(R.string.resolution, Resolution.entries, resolution, { it.label }) {
                resolution = it
            }
            Choice(R.string.frame_rate, Settings.FPS_CHOICES, fps, { it.toString() }) {
                fps = it
            }
            Choice(
                R.string.bitrate,
                Settings.BITRATE_CHOICES,
                bitrate,
                { (it / 1_000_000.0).toString().removeSuffix(".0") },
            ) { bitrate = it }
            Choice(
                R.string.orientation,
                PictureOrientation.entries,
                orientation,
                { stringResource(it.label) },
            ) { orientation = it }

            Toggle(R.string.microphone, R.string.microphone_detail, microphone) {
                microphone = it
            }
            Toggle(R.string.talkback, R.string.talkback_detail, talkback) {
                talkback = it
            }
            Toggle(R.string.discovery, R.string.discovery_detail, discovery) {
                discovery = it
            }
            Toggle(R.string.keep_screen_on, R.string.keep_screen_on_detail, keepScreenOn) {
                keepScreenOn = it
            }
            Toggle(
                R.string.standby_when_idle,
                R.string.standby_when_idle_detail,
                standbyWhenIdle,
            ) { standbyWhenIdle = it }

            Field(R.string.username, rawUsername, usernameError) { rawUsername = it }
            Field(
                R.string.password,
                password,
                if (password.isEmpty()) R.string.required else null,
                KeyboardType.Password,
            ) { password = it }
            OutlinedTextField(
                value = port,
                onValueChange = { port = it },
                label = { Text(stringResource(R.string.port)) },
                isError = portNumber == null,
                supportingText = {
                    if (portNumber == null) Text(stringResource(R.string.port_invalid))
                },
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                modifier = Modifier.fillMaxWidth(),
            )

            if (running) {
                Text(
                    stringResource(R.string.restart_note),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp, Alignment.End)) {
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) }
                Button(
                    onClick = {
                        portNumber?.let {
                            onSave(
                                settings.copy(
                                    name = name.trim(),
                                    username = username,
                                    password = password,
                                    port = it,
                                    resolution = resolution,
                                    fps = fps,
                                    bitrate = bitrate,
                                    orientation = orientation,
                                    microphone = microphone,
                                    talkback = talkback,
                                    discovery = discovery,
                                    keepScreenOn = keepScreenOn,
                                    standbyWhenIdle = standbyWhenIdle,
                                ),
                            )
                        }
                    },
                    enabled = valid,
                ) { Text(stringResource(R.string.save)) }
            }
        }
    }
}

private val PictureOrientation.label
    get() = when (this) {
        PictureOrientation.AUTO -> R.string.orientation_auto
        PictureOrientation.PORTRAIT -> R.string.orientation_portrait
        PictureOrientation.LANDSCAPE -> R.string.orientation_landscape
        PictureOrientation.LANDSCAPE_FLIPPED -> R.string.orientation_landscape_flipped
    }

@Composable
private fun Field(
    label: Int,
    value: String,
    errorText: Int?,
    keyboard: KeyboardType = KeyboardType.Text,
    onChange: (String) -> Unit,
) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(stringResource(label)) },
        isError = errorText != null,
        supportingText = errorText?.let { res -> { Text(stringResource(res)) } },
        singleLine = true,
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = keyboard),
        modifier = Modifier.fillMaxWidth(),
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun <T> Choice(
    label: Int,
    choices: List<T>,
    selected: T,
    name: @Composable (T) -> String,
    onSelect: (T) -> Unit,
) {
    Column {
        Text(stringResource(label), style = MaterialTheme.typography.labelLarge)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (choice in choices) {
                FilterChip(
                    selected = choice == selected,
                    onClick = { onSelect(choice) },
                    label = { Text(name(choice)) },
                )
            }
        }
    }
}

@Composable
private fun Toggle(title: Int, detail: Int, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().toggleable(checked, role = Role.Switch, onValueChange = onChange),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(title), style = MaterialTheme.typography.labelLarge)
            Text(
                stringResource(detail),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Switch(checked, onCheckedChange = null)
    }
}
