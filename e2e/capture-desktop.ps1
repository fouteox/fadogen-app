# Saves a PNG of the whole Windows desktop to the path given, the one view of
# a dialog the OS raises outside the app's webview, which WebDriver screenshots
# never show. The suite takes one when a test fails, and the consent watcher
# takes one of each Security Warning it meets.
param([Parameter(Mandatory)][string]$Path)

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bitmap = [System.Drawing.Bitmap]::new($bounds.Width, $bounds.Height)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
try {
  $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
  $bitmap.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
} finally {
  $graphics.Dispose()
  $bitmap.Dispose()
}
