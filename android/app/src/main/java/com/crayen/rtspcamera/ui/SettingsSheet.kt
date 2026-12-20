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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
    var draft by remember { mutableStateOf(settings) }
    var port by remember { mutableStateOf(settings.port.toString()) }
    val portNumber = port.toIntOrNull()?.takeIf(Settings::isPortAllowed)
    // A colon would end the username in an address and in the login.
    val username = draft.username.trim()
    val valid = draft.name.isNotBlank() && username.isNotEmpty() && ':' !in username &&
        draft.password.isNotEmpty() && portNumber != null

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

            Field(R.string.camera_name, draft.name, draft.name.isBlank()) {
                draft = draft.copy(name = it)
            }
            Choice(R.string.resolution, Resolution.entries, draft.resolution, { it.label }) {
                draft = draft.copy(resolution = it)
            }
            Choice(R.string.frame_rate, Settings.FPS_CHOICES, draft.fps, { it.toString() }) {
                draft = draft.copy(fps = it)
            }
            Choice(
                R.string.bitrate,
                Settings.BITRATE_CHOICES,
                draft.bitrate,
                { (it / 1_000_000.0).toString().removeSuffix(".0") },
            ) { draft = draft.copy(bitrate = it) }
            Choice(
                R.string.orientation,
                PictureOrientation.entries,
                draft.orientation,
                { stringResource(it.label) },
            ) { draft = draft.copy(orientation = it) }

            Toggle(R.string.microphone, R.string.microphone_detail, draft.microphone) {
                draft = draft.copy(microphone = it)
            }
            Toggle(R.string.talkback, R.string.talkback_detail, draft.talkback) {
                draft = draft.copy(talkback = it)
            }
            Toggle(R.string.discovery, R.string.discovery_detail, draft.discovery) {
                draft = draft.copy(discovery = it)
            }

            Field(R.string.username, draft.username, username.isEmpty() || ':' in username) {
                draft = draft.copy(username = it)
            }
            Field(
                R.string.password, draft.password, draft.password.isEmpty(), KeyboardType.Password,
            ) { draft = draft.copy(password = it) }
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
                                draft.copy(port = it, username = username, name = draft.name.trim()),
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
    invalid: Boolean,
    keyboard: KeyboardType = KeyboardType.Text,
    onChange: (String) -> Unit,
) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(stringResource(label)) },
        isError = invalid,
        supportingText = if (value.isBlank()) {
            { Text(stringResource(R.string.required)) }
        } else {
            null
        },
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
