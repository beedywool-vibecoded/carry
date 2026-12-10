package casa.mignon.carry

import android.os.Bundle
import casa.mignon.carry.sync.Triggers
import com.getcapacitor.BridgeActivity

// Carry's UI: Capacitor's WebView around web/dist, with Carry's plugin registered first. The
// syncing itself doesn't need it: the watcher and the worker run without the WebView.
class MainActivity : BridgeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        registerPlugin(CarryPlugin::class.java)
        super.onCreate(savedInstanceState)
        // Opening Carry starts the watcher again if Android stopped it
        Triggers.apply(this)
    }
}
