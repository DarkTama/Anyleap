package dev.anyleap.companion.shell

import java.lang.reflect.InvocationTargetException

/**
 * Ends every automatic Do Not Disturb rule that is running (a schedule), as the shell user:
 * `CLASSPATH=<apk> app_process / dev.anyleap.companion.shell.EndDnd`, started by the desktop over adb.
 * `cmd notification set_dnd off` leaves such a rule on. It is not an app component and takes no
 * arguments. The rule stays enabled and starts again at its next window; no setting of any rule
 * is changed. It prints `ended=<count>` or `failed=<exception class>`, never a rule name.
 */
object EndDnd {
    private const val STATE_FALSE = 0

    @JvmStatic
    fun main(args: Array<String>) {
        println(answerOf { run() })
    }

    private fun run(): String {
        val manager = notificationManager()
        val ids = ruleIds(invoke(manager, "getAutomaticZenRules"))
        return endActive(ids, { id -> invoke(manager, "getAutomaticZenRuleState", id) as Int }, { id -> end(manager, id) })
    }

    /** Off from the user's side, so it stays off until the schedule's window is over. */
    private fun end(manager: Any, id: String) {
        val rule = invoke(manager, "getAutomaticZenRule", id) ?: error("rule gone")
        val conditionId = rule.javaClass.getMethod("getConditionId").invoke(rule)
        val condition = Class.forName("android.service.notification.Condition")
        val source = condition.getField("SOURCE_USER_ACTION").getInt(null)
        val made = condition.constructors.firstOrNull {
            val p = it.parameterTypes
            p.size == 4 && p[0] == android.net.Uri::class.java && p[2] == Int::class.javaPrimitiveType && p[3] == Int::class.javaPrimitiveType
        } ?: error("no condition")
        invoke(manager, "setAutomaticZenRuleState", id, made.newInstance(conditionId, "AnyLeap", STATE_FALSE, source))
    }

    private fun notificationManager(): Any {
        val binder = Class.forName("android.os.ServiceManager").getMethod("getService", String::class.java).invoke(null, "notification")
        return Class.forName("android.app.INotificationManager\$Stub").getMethod("asInterface", Class.forName("android.os.IBinder")).invoke(null, binder)
            ?: error("no notification service")
    }

    private fun invoke(target: Any, name: String, vararg args: Any?): Any? {
        val method = target.javaClass.methods.firstOrNull { it.name == name && it.parameterTypes.size == args.size }
            ?: throw NoSuchMethodException(name)
        return method.invoke(target, *args)
    }
}

/** What to print for [block]: its answer, or `failed=` and the class of what went wrong. */
fun answerOf(block: () -> String): String = try {
    block()
} catch (e: Throwable) {
    var cause: Throwable = e
    while (cause is InvocationTargetException && cause.cause != null) cause = cause.cause!!
    "failed=" + cause.javaClass.simpleName
}

/**
 * The ids of every rule [getAutomaticZenRules] returned: a map keyed by id on Android 14 and 15,
 * a list wrapper of entries that hold their id on Android 16. Anything else is an error.
 */
fun ruleIds(result: Any?): List<String> = when {
    result is Map<*, *> -> result.keys.map { it as? String ?: error("unexpected rule key") }
    result == null -> error("no rules")
    else -> {
        val list = result.javaClass.getMethod("getList").invoke(result) as? List<*> ?: error("unexpected rule list")
        list.map { entry ->
            val field = entry?.javaClass?.declaredFields?.firstOrNull { it.name == "mId" } ?: error("unexpected rule entry")
            field.isAccessible = true
            field.get(entry) as? String ?: error("unexpected rule id")
        }
    }
}

/** Ends each rule in [ids] whose [state] is on (1) and says how many. */
fun endActive(ids: List<String>, state: (String) -> Int, end: (String) -> Unit): String {
    val active = ids.filter { state(it) == 1 }
    active.forEach(end)
    return "ended=${active.size}"
}
