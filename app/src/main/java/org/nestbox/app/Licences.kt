package org.nestbox.app

import android.content.Context
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Scaffold
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import org.json.JSONObject

/**
 * Card K7: the licences of the app and of everything packaged in it. The
 * list is made by `nb.py licences` from Cargo and Gradle's resolved
 * dependencies and lives in `assets/licences/`.
 */
object Licences {
    data class Component(
        val name: String,
        val version: String,
        val licence: String,
        val origin: String,
        /** Asset names under `licences/`. */
        val texts: List<String>,
    )

    fun load(context: Context): List<Component> {
        val j = JSONObject(context.assets.open("licences/index.json").bufferedReader().readText())
        val arr = j.getJSONArray("components")
        return (0 until arr.length()).map { i ->
            val c = arr.getJSONObject(i)
            val t = c.getJSONArray("texts")
            Component(
                c.getString("name"), c.getString("version"), c.getString("licence"), c.getString("origin"),
                (0 until t.length()).map { t.getString(it) },
            )
        }
    }

    fun text(context: Context, component: Component): String =
        component.texts.joinToString("\n\n————————\n\n") { name ->
            context.assets.open("licences/$name").bufferedReader().readText()
        }
}

@Composable
fun LicencesScreen(components: List<Licences.Component>, onOpen: (Licences.Component) -> Unit, modifier: Modifier = Modifier) {
    LazyColumn(modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        item {
            Text(
                "Nestbox is free software under the GNU General Public License, version 3 or later. " +
                    "It contains the components below. The guest systems (ROMs) carry their own licences.\n\n" +
                    "The Android robot is reproduced or modified from work created and shared by Google and " +
                    "used according to terms described in the Creative Commons 3.0 Attribution License. " +
                    "Android is a trademark of Google LLC.",
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.padding(bottom = 12.dp),
            )
        }
        items(components, key = { it.name + "@" + it.version }) { c ->
            Column(
                Modifier.fillMaxWidth().clickable { onOpen(c) }.padding(vertical = 8.dp).testTag("licence-${c.name}"),
            ) {
                Text(if (c.version.isEmpty()) c.name else "${c.name} ${c.version}", style = MaterialTheme.typography.bodyLarge)
                Text("${c.licence} · ${c.origin}", style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
fun LicenceTextScreen(component: Licences.Component, text: String, modifier: Modifier = Modifier) {
    LazyColumn(modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
        // One item per paragraph: a single Text with a long licence is slow to lay out.
        items(text.split("\n\n")) { para ->
            SelectionContainer {
                Text(para, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(bottom = 8.dp).testTag("licence-text"))
            }
        }
    }
}

class LicencesActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        val components = Licences.load(this)
        setContent {
            NestboxTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    var open by remember { mutableStateOf<Licences.Component?>(null) }
                    val shown = open
                    Scaffold(
                        topBar = {
                            BackTopBar(shown?.name ?: "Licences", onBack = { if (shown == null) finish() else open = null })
                        },
                    ) { padding ->
                        if (shown == null) {
                            LicencesScreen(components, { open = it }, Modifier.padding(padding))
                        } else {
                            BackHandler { open = null }
                            val text = remember(shown) { Licences.text(this, shown) }
                            LicenceTextScreen(shown, text, Modifier.padding(padding))
                        }
                    }
                }
            }
        }
    }
}
