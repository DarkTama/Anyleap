package dev.anyleap.companion.ui.pair

import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.util.concurrent.Executors
import zxingcpp.BarcodeReader

/** Back-camera preview that reports the text of every QR code it sees. */
@Composable
fun QrScanner(onText: (String) -> Unit, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val callback by rememberUpdatedState(onText)
    val view = remember { PreviewView(context) }

    DisposableEffect(owner) {
        val worker = Executors.newSingleThreadExecutor()
        val main = ContextCompat.getMainExecutor(context)
        val reader = BarcodeReader(BarcodeReader.Options(formats = setOf(BarcodeReader.Format.QR_CODE)))
        val provider = ProcessCameraProvider.getInstance(context)
        val preview = Preview.Builder().build()
        val analysis = ImageAnalysis.Builder().build()
        var disposed = false
        analysis.setAnalyzer(worker) { image ->
            image.use { frame -> reader.read(frame).firstNotNullOfOrNull { it.text }?.let { main.execute { callback(it) } } }
        }
        provider.addListener({
            if (!disposed) {
                preview.surfaceProvider = view.surfaceProvider
                // A device without a usable back camera keeps an empty frame; Enter PIN still works.
                runCatching {
                    provider.get().bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
                }
            }
        }, main)
        onDispose {
            disposed = true
            if (provider.isDone) provider.get().unbind(preview, analysis)
            analysis.clearAnalyzer()
            worker.shutdown()
        }
    }
    AndroidView({ view }, modifier)
}
