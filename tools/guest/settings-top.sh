# Opens the guest's Settings fresh, with its list at the top.
am force-stop com.android.settings
am start -W -n com.android.settings/.Settings | grep Status
