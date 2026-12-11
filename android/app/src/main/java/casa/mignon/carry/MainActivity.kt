package casa.mignon.carry

import android.content.Intent
import android.os.Bundle
import casa.mignon.carry.sync.Triggers
import com.getcapacitor.BridgeActivity

// Carry's UI: Capacitor's WebView around web/dist, with Carry's plugin registered first. The
// syncing itself doesn't need it: the watcher and the worker run without the WebView.
class MainActivity : BridgeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        registerPlugin(CarryPlugin::class.java)
        if (savedInstanceState == null) intent?.getStringExtra(OPEN)?.let { CarryPlugin.pendingOpen = it }
        super.onCreate(savedInstanceState)
        // Opening Carry starts the watcher again if Android stopped it
        Triggers.apply(this)
    }

    /** Already open: a widget's sync or a notification brings it to that page. */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        val path = intent.getStringExtra(OPEN) ?: return
        CarryPlugin.instance?.open(path) ?: run { CarryPlugin.pendingOpen = path }
    }

    companion object {
        /** Extra: the UI route to open ("/sync/<id>") */
        const val OPEN = "casa.mignon.carry.OPEN"
    }
}
