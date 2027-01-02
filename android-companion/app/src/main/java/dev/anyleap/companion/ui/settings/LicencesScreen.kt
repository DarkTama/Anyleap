package dev.anyleap.companion.ui.settings

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.anyleap.companion.R
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** In the package only with the phone helper (`app/build.gradle.kts`). */
private val NOTICES = listOf("licences.txt", "apache-2.0.txt")

/** The notices of everything the phone helper adds to the app (SPEC-45). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LicencesScreen(onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val context = LocalContext.current
    // One item a paragraph: the whole text is long.
    val paragraphs by produceState(emptyList<String>()) {
        value = withContext(Dispatchers.IO) {
            NOTICES.flatMap { name ->
                context.assets.open(name).bufferedReader().use { it.readText() }.replace("\r", "").split("\n\n")
            }.filter { it.isNotBlank() }
        }
    }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Licences") },
                navigationIcon = {
                    IconButton(onBack, Modifier.semantics { contentDescription = "Back" }) { LineIcon(R.drawable.ic_back) }
                },
            )
        },
    ) { padding ->
        LazyColumn(
            Modifier.fillMaxSize().consumeWindowInsets(padding).padding(horizontal = 16.dp),
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            items(paragraphs) { Muted(it) }
        }
    }
}
